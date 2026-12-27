use instant::Instant;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use warp_sftp::{Client, Entry, Target, child_path};
use warpui::ViewContext;
use warpui::platform::{FilePickerConfiguration, SaveFilePickerConfiguration};

use super::{Page, Panel, Request, Terminal};

#[derive(Clone, Debug)]
pub(in crate::workspace::view) enum Action {
    Go,
    Up,
    Refresh,
    Hidden,
    Select(usize),
    Mkdir,
    Rename,
    Delete,
    Confirm,
    Upload,
    Drop(Vec<String>),
    Download,
    Insert,
    Cd,
    Edit,
    Create,
    Save,
    Cancel,
    Disconnect,
    LocalDir(PathBuf),
    UploadLocal(PathBuf),
    DownloadHere,
}

#[derive(Default)]
pub(super) struct Local {
    pub path: PathBuf,
    pub entries: Vec<(bool, PathBuf)>,
    pub scroll: warpui::elements::ClippedScrollStateHandle,
    generation: Uuid,
}

#[derive(Default)]
pub(super) struct Browser {
    pub name: String,
    pub path: String,
    pub entries: Vec<Entry>,
    pub selected: Option<usize>,
    pub hidden: bool,
    pub follow: bool,
    pub busy: bool,
    pub confirm: bool,
    pub editor: Option<(String, Option<String>)>,
    pub target: Option<Target>,
    client: Option<Arc<Client>>,
    generation: Uuid,
}

impl Browser {
    pub fn entry(&self) -> Option<&Entry> {
        self.selected.and_then(|i| self.entries.get(i))
    }
    pub fn selection_path(&self) -> Option<String> {
        child_path(&self.path, &self.entry()?.name).ok()
    }
}

pub(super) struct Job {
    id: Uuid,
    target: Target,
    pub host: String,
    pub local: PathBuf,
    pub remote: String,
    pub upload: bool,
    pub state: State,
}
pub(super) enum State {
    Queued,
    Running(CancellationToken, u64, u64),
    Failed(String),
    Done,
}
impl Job {
    pub fn finished(&self) -> bool {
        matches!(self.state, State::Done | State::Failed(_))
    }
    pub fn label(&self) -> String {
        match &self.state {
            State::Queued => "Waiting".into(),
            State::Done => "Completed".into(),
            State::Failed(error) => error.clone(),
            State::Running(_, done, total) => format!("{done} / {total} bytes"),
        }
    }
}

impl Panel {
    pub(super) fn load_local_if_needed(&mut self, ctx: &mut ViewContext<Self>) {
        if self.library.dual_pane
            && self.page == Page::Files
            && self.local.path.as_os_str().is_empty()
            && let Some(home) = dirs::home_dir()
        {
            self.list_local(home, ctx);
        }
    }

    fn list_local(&mut self, path: PathBuf, ctx: &mut ViewContext<Self>) {
        let generation = Uuid::new_v4();
        self.local.generation = generation;
        ctx.spawn(
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut entries = Vec::new();
                    for item in std::fs::read_dir(&path)? {
                        let item = item?;
                        let kind = item.file_type()?;
                        if kind.is_dir() || kind.is_file() {
                            entries.push((kind.is_dir(), item.path()));
                        }
                    }
                    entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
                    anyhow::Ok((path, entries))
                })
                .await?
            },
            move |me, result: Result<_>, ctx| {
                if me.local.generation != generation {
                    return;
                }
                match result {
                    Ok((path, entries)) => {
                        me.local.path = path;
                        me.local.entries = entries;
                        me.local.scroll.scroll_to(warpui::units::Pixels::zero());
                    }
                    Err(e) => me.status = e.to_string(),
                }
                ctx.notify();
            },
        );
    }
    pub(super) fn follow_terminal(&mut self, t: Terminal, ctx: &mut ViewContext<Self>) {
        if self.page != Page::Files {
            self.change_page(Page::Files, ctx);
        }
        self.connect(t.name, Target::Socket(t.socket), t.cwd, true, ctx);
    }

    pub(super) fn connect(
        &mut self,
        name: String,
        target: Target,
        path: String,
        follow: bool,
        ctx: &mut ViewContext<Self>,
    ) {
        if self.browser.target.as_ref() != Some(&target) {
            self.browser = Browser {
                name,
                target: Some(target),
                ..Default::default()
            };
        }
        self.browser.follow = follow;
        self.list(path, ctx);
    }

    fn list(&mut self, path: String, ctx: &mut ViewContext<Self>) {
        let Some(target) = self.browser.target.clone() else {
            return;
        };
        let generation = Uuid::new_v4();
        self.browser.generation = generation;
        self.browser.busy = true;
        self.browser.confirm = false;
        let client = self.browser.client.clone();
        ctx.spawn(
            async move {
                let client = match client {
                    Some(c) => c,
                    None => Arc::new(Client::connect(&target).await?),
                };
                let (dir, entries) = client.list(&path).await?;
                anyhow::Ok((client, dir, entries))
            },
            move |me, result, ctx| {
                if generation != me.browser.generation {
                    return;
                }
                me.browser.busy = false;
                match result {
                    Ok((client, dir, entries)) => {
                        me.browser.client = Some(client);
                        me.browser.path = dir;
                        me.browser.entries = entries;
                        me.browser.selected = None;
                        if me.page == Page::Files {
                            me.set_field(0, &me.browser.path, ctx);
                            me.set_field(1, "", ctx);
                            me.scroll.scroll_to(warpui::units::Pixels::zero());
                        }
                    }
                    Err(e) => {
                        me.browser.client = None;
                        me.browser.entries.clear();
                        me.browser.selected = None;
                        me.browser.path.clear();
                        me.status = format!("{e:#}");
                    }
                }
                ctx.notify();
            },
        );
    }

    pub(super) fn file_action(
        &mut self,
        action: &Action,
        ctx: &mut ViewContext<Self>,
    ) -> Result<()> {
        if matches!(action, Action::Disconnect) {
            self.browser = Browser::default();
            return Ok(());
        }
        ensure!(!self.browser.busy, "Wait for the current operation");
        let dir = self.browser.path.clone();
        let selected = self.browser.selection_path();
        let selection = || selected.clone().context("Select an entry");
        let generation = self.browser.generation;
        let client = self.browser.client.clone();
        let session = || client.clone().context("Reconnect first");
        let name = self.field(1, ctx);
        match action {
            Action::LocalDir(path) => self.list_local(path.clone(), ctx),
            Action::UploadLocal(path) => {
                ensure!(!dir.is_empty(), "Connect to a host first");
                let remote = child_path(
                    &dir,
                    path.file_name()
                        .and_then(|s| s.to_str())
                        .context("Invalid local filename")?,
                )?;
                self.enqueue(path.clone(), remote, true);
                self.schedule(ctx);
            }
            Action::DownloadHere => {
                ensure!(
                    !self.local.path.as_os_str().is_empty(),
                    "Select a local folder"
                );
                let local = self
                    .local
                    .path
                    .join(&self.browser.entry().context("Select a file")?.name);
                self.enqueue(local, selection()?, false);
                self.schedule(ctx);
            }
            Action::Disconnect => unreachable!(),
            Action::Refresh => self.list(if dir.is_empty() { ".".into() } else { dir }, ctx),
            Action::Go | Action::Up => {
                self.browser.follow = false;
                let path = if matches!(action, Action::Up) {
                    format!("{dir}/..")
                } else {
                    self.field(0, ctx)
                };
                self.list(path, ctx);
            }
            Action::Hidden => self.browser.hidden = !self.browser.hidden,
            Action::Select(index) => {
                let item = self.browser.entries.get(*index).context("List changed")?;
                self.browser.confirm = false;
                if item.directory && self.browser.selected == Some(*index) {
                    self.browser.follow = false;
                    self.list(selection()?, ctx);
                } else {
                    self.set_field(1, &item.name, ctx);
                    self.browser.selected = Some(*index);
                }
            }
            Action::Insert => ctx.emit(Request::Insert(
                shell_words::quote(&selection()?).into_owned(),
            )),
            Action::Cd => ctx.emit(Request::Insert(format!(
                "cd -- {}",
                shell_words::quote(&dir)
            ))),
            Action::Delete => {
                selection()?;
                self.browser.confirm = true;
            }
            Action::Cancel => {
                self.browser.editor = None;
                self.browser.confirm = false;
            }
            Action::Create => {
                let path = child_path(&dir, &name)?;
                self.browser.follow = false;
                self.browser.editor = Some((path, None));
                self.set_field(4, "", ctx);
            }
            Action::Edit => {
                let path = selection()?;
                let client = session()?;
                self.browser.busy = true;
                self.browser.follow = false;
                ctx.spawn(
                    async move { client.text(&path).await.map(|s| (path, s)) },
                    move |me, result, ctx| {
                        if generation != me.browser.generation {
                            return;
                        }
                        me.browser.busy = false;
                        match result {
                            Ok((path, text)) => {
                                me.set_field(4, &text, ctx);
                                me.browser.editor = Some((path, Some(text)));
                            }
                            Err(e) => me.status = e.to_string(),
                        }
                        ctx.notify();
                    },
                );
            }
            Action::Mkdir | Action::Rename | Action::Confirm | Action::Save => {
                let client = session()?;
                self.browser.follow = false;
                let op = action.clone();
                let editor = self.browser.editor.clone();
                let body = self.field(4, ctx);
                let directory = self.browser.entry().is_some_and(|e| e.directory);
                let confirmed = self.browser.confirm;
                self.browser.confirm = false;
                self.browser.busy = true;
                ctx.spawn(
                    async move {
                        match op {
                            Action::Mkdir => client.mkdir(&child_path(&dir, &name)?).await,
                            Action::Rename => {
                                client
                                    .rename(
                                        &selected.context("Select an entry")?,
                                        &child_path(&dir, &name)?,
                                    )
                                    .await
                            }
                            Action::Confirm if confirmed => {
                                client
                                    .remove(&selected.context("Select an entry")?, directory)
                                    .await
                            }
                            Action::Save => {
                                let (path, original) = editor.context("No open file")?;
                                client.save_text(&path, original.as_deref(), &body).await
                            }
                            _ => anyhow::bail!("Invalid operation"),
                        }
                    },
                    move |me, result, ctx| {
                        if generation != me.browser.generation {
                            return;
                        }
                        me.browser.busy = false;
                        match result {
                            Ok(()) => {
                                me.browser.editor = None;
                                me.list(me.browser.path.clone(), ctx);
                            }
                            Err(e) => me.status = e.to_string(),
                        }
                        ctx.notify();
                    },
                );
            }
            Action::Upload => ctx.open_file_picker(
                move |result, ctx| {
                    if let Ok(paths) = result
                        && let Some(handle) = ctx.handle().upgrade(ctx)
                    {
                        handle.update(ctx, |me, ctx| {
                            if me.browser.generation == generation {
                                me.upload(&paths, ctx);
                            }
                        });
                    }
                },
                FilePickerConfiguration::new().allow_multi_select(),
            ),
            Action::Drop(paths) => self.upload(paths, ctx),
            Action::Download => {
                let remote = selection()?;
                let filename = self.browser.entry().context("Select a file")?.name.clone();
                ctx.open_save_file_picker(
                    move |path, me, ctx| {
                        if generation == me.browser.generation
                            && let Some(path) = path
                        {
                            me.enqueue(path.into(), remote, false);
                            me.schedule(ctx);
                        }
                    },
                    SaveFilePickerConfiguration::new().with_default_filename(filename),
                );
            }
        }
        Ok(())
    }

    fn upload(&mut self, paths: &[String], ctx: &mut ViewContext<Self>) {
        for path in paths {
            let local = PathBuf::from(path);
            if let Some(name) = local.file_name().and_then(|s| s.to_str())
                && let Ok(remote) = child_path(&self.browser.path, name)
            {
                self.enqueue(local, remote, true);
            }
        }
        self.schedule(ctx);
    }
    fn enqueue(&mut self, local: PathBuf, remote: String, upload: bool) {
        if let Some(target) = self.browser.target.clone() {
            self.jobs.push(Job {
                id: Uuid::new_v4(),
                host: self.browser.name.clone(),
                target,
                local,
                remote,
                upload,
                state: State::Queued,
            });
        }
    }
    pub(super) fn control_job(&mut self, index: usize, ctx: &mut ViewContext<Self>) {
        if let Some(job) = self.jobs.get_mut(index) {
            match &job.state {
                State::Running(token, ..) => token.cancel(),
                State::Queued => job.state = State::Failed("Cancelled".into()),
                State::Failed(_) => job.state = State::Queued,
                State::Done => return,
            }
        }
        self.schedule(ctx);
    }
    fn schedule(&mut self, ctx: &mut ViewContext<Self>) {
        ctx.notify();
        let running = self
            .jobs
            .iter()
            .filter(|j| matches!(j.state, State::Running(..)))
            .count();
        for job in self
            .jobs
            .iter_mut()
            .filter(|j| matches!(j.state, State::Queued))
            .take(2usize.saturating_sub(running))
        {
            let (id, target, local, remote, upload) = (
                job.id,
                job.target.clone(),
                job.local.clone(),
                job.remote.clone(),
                job.upload,
            );
            let token = CancellationToken::new();
            job.state = State::Running(token.clone(), 0, 0);
            let (tx, rx) = async_channel::bounded(2);
            ctx.spawn_stream_local(
                rx,
                move |me, (done, total), ctx| {
                    if let Some(job) = me.jobs.iter_mut().find(|j| j.id == id)
                        && let State::Running(_, n, size) = &mut job.state
                    {
                        *n = done;
                        *size = total;
                        ctx.notify();
                    }
                },
                |_, _| {},
            );
            ctx.spawn(
                async move {
                    let client = Client::connect(&target).await?;
                    let last = std::sync::Mutex::new(Instant::now());
                    client
                        .transfer(&local, &remote, upload, token, |done, total| {
                            if let Ok(mut tick) = last.lock()
                                && (done == total || tick.elapsed() >= Duration::from_millis(150))
                            {
                                let _ = tx.try_send((done, total));
                                *tick = Instant::now();
                            }
                        })
                        .await
                },
                move |me, result, ctx| {
                    if let Some(job) = me.jobs.iter_mut().find(|j| j.id == id) {
                        let refresh = result.is_ok()
                            && upload
                            && me.browser.target.as_ref() == Some(&job.target)
                            && !me.browser.busy
                            && me.browser.editor.is_none();
                        job.state = match result {
                            Ok(()) => State::Done,
                            Err(e) => State::Failed(format!("{e:#}")),
                        };
                        if refresh {
                            me.list(me.browser.path.clone(), ctx);
                        }
                        if !upload && !me.local.path.as_os_str().is_empty() {
                            me.list_local(me.local.path.clone(), ctx);
                        }
                    }
                    me.schedule(ctx);
                },
            );
        }
    }
}
