mod drop_zone;
mod files;
mod render;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;
use warp_core::ui::appearance::Appearance;
use warp_sftp::Target;
use warp_sftp::library::{Library, Profile, Snippet};
use warpui::elements::{ClippedScrollStateHandle, MouseStateHandle};
use warpui::{AppContext, Entity, SingletonEntity, TypedActionView, ViewContext, ViewHandle};

use super::{
    CommandTemplate, InitContent, PaneMode, PaneTemplateType, PanesLayout, QueryFilter, Workspace,
    remote_hosts,
};
use crate::editor::{
    EditorOptions, EditorView, EnterAction, EnterSettings, Event as EditorEvent,
    SingleLineEditorOptions, TextOptions,
};
use files::{Browser, Job};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Page {
    Hosts,
    Files,
    Commands,
    Transfers,
}

#[derive(Clone, Debug)]
pub(super) enum Request {
    Close,
    Connect(String),
    Insert(String),
    InsertForHost(String, String),
    Workflows,
    ActiveFiles,
    Config,
    Layout,
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    Page(Page),
    Request(Request),
    Reload,
    New,
    Save,
    Cancel,
    Delete,
    Confirm,
    Favorite,
    Select(Uuid),
    Edit,
    CopyAlias(String),
    Files(String, Target),
    File(files::Action),
    Transfer(usize),
    ClearFinished,
    Insert,
    DualPane,
    Pin,
}

#[derive(Clone, PartialEq, Eq)]
struct Terminal {
    name: String,
    socket: PathBuf,
    cwd: String,
}

impl Workspace {
    pub(super) fn restore_remote_panel(&self, ctx: &mut ViewContext<Self>) {
        ctx.spawn(
            async {
                tokio::task::spawn_blocking(|| {
                    Library::load(&library_path()).is_ok_and(|lib| lib.open_on_start)
                })
                .await
                .unwrap_or(false)
            },
            |me, open, ctx| {
                if open
                    && me.remote_panel.is_none()
                    && me.get_pane_group_view(me.active_tab_index).is_some()
                {
                    me.toggle_remote(ctx);
                    me.focus_active_tab(ctx);
                }
            },
        );
    }
    pub(super) fn open_sftp(&mut self, host: &str, ctx: &mut ViewContext<Self>) {
        if !self.remote_open {
            self.toggle_remote(ctx);
        }
        if let Some(panel) = &self.remote_panel {
            panel.update(ctx, |p, ctx| {
                if p.editing || p.browser.editor.is_some() || p.browser.busy {
                    p.status = "Finish the current operation first".into();
                } else {
                    p.change_page(Page::Files, ctx);
                    p.connect(
                        host.into(),
                        Target::Host {
                            address: host.into(),
                            port: None,
                        },
                        ".".into(),
                        false,
                        ctx,
                    );
                }
                ctx.notify();
            });
        }
    }
    pub(super) fn save_quick_command(&mut self, ctx: &mut ViewContext<Self>) {
        let Some(view) = self.active_session_view(ctx) else {
            return;
        };
        let command = view.update(ctx, |v, ctx| v.selected_commands(ctx));
        if command.is_empty() {
            return;
        }
        if !self.remote_open {
            self.toggle_remote(ctx);
        }
        if let Some(panel) = &self.remote_panel {
            panel.update(ctx, |p, ctx| {
                if p.editing || p.browser.editor.is_some() || p.browser.busy {
                    p.status = "Finish editing before saving a command".into();
                } else {
                    p.change_page(Page::Commands, ctx);
                    p.edit(ctx);
                    p.set_field(4, &command, ctx);
                }
                ctx.notify();
            });
        }
    }
    fn current_remote(&self, ctx: &mut ViewContext<Self>) -> Option<Terminal> {
        self.get_pane_group_view(self.active_tab_index)?;
        let session = self.get_active_session(ctx)?;
        let socket = session.ssh_control_socket()?.to_owned();
        let cwd = self
            .active_session_view(ctx)?
            .as_ref(ctx)
            .pwd()
            .unwrap_or_else(|| ".".into());
        Some(Terminal {
            name: format!("{}@{}", session.user(), session.hostname()),
            socket,
            cwd,
        })
    }

    pub(super) fn toggle_remote(&mut self, ctx: &mut ViewContext<Self>) {
        self.remote_open = !self.remote_open;
        if self.remote_open {
            if self.remote_panel.is_none() {
                let panel = ctx.add_typed_action_view(Panel::new);
                ctx.subscribe_to_view(&panel, |me, panel, request, ctx| match request {
                    Request::Layout => ctx.notify(),
                    Request::Close => {
                        me.remote_open = false;
                        me.focus_active_tab(ctx);
                        ctx.notify();
                    }
                    Request::Connect(command) => {
                        me.add_tab_with_pane_layout(
                            PanesLayout::Template(PaneTemplateType::PaneTemplate {
                                cwd: PathBuf::new(),
                                commands: vec![CommandTemplate {
                                    exec: command.clone(),
                                }],
                                is_focused: Some(true),
                                pane_mode: PaneMode::Terminal,
                                shell: None,
                            }),
                            Arc::new(Default::default()),
                            Some(command.clone()),
                            ctx,
                        );
                    }
                    Request::Insert(text) | Request::InsertForHost(text, _) => {
                        if let Request::InsertForHost(_, host) = request
                            && me.current_remote(ctx).is_none_or(|t| &t.name != host)
                        {
                            panel.update(ctx, |p, ctx| {
                                p.status = "Switch to the assigned SSH session".into();
                                ctx.notify();
                            });
                            return;
                        }
                        me.focus_active_tab(ctx);
                        me.insert_in_input(text, false, false, false, ctx);
                    }
                    Request::Workflows => me.show_command_search(
                        Some(QueryFilter::Workflows),
                        &InitContent::Custom(String::new()),
                        ctx,
                    ),
                    Request::Config =>
                    {
                        #[cfg(feature = "local_fs")]
                        if let Some(home) = dirs::home_dir() {
                            me.edit_local_config(
                                home.join(".ssh/config"),
                                "# Host dev\n#     HostName example.com\n",
                                ctx,
                            );
                        }
                    }
                    Request::ActiveFiles => {
                        let current = me.current_remote(ctx);
                        panel.update(ctx, |p, ctx| {
                            if let Some(t) = current {
                                p.follow_terminal(t, ctx);
                            } else {
                                p.status =
                                    "Open a Warp SSH session first, or choose Files on a host."
                                        .into();
                                ctx.notify();
                            }
                        });
                    }
                });
                self.remote_panel = Some(panel);
            }
            self.track_remote(ctx);
            if let Some(panel) = &self.remote_panel {
                ctx.focus(panel);
            }
        } else {
            self.focus_active_tab(ctx);
        }
        ctx.notify();
    }

    fn track_remote(&mut self, ctx: &mut ViewContext<Self>) {
        if self.remote_open {
            let current = self.current_remote(ctx);
            if let Some(panel) = &self.remote_panel
                && panel.as_ref(ctx).terminal != current
            {
                panel.update(ctx, |p, ctx| {
                    p.terminal = current.clone();
                    if p.browser.follow && p.page == Page::Files {
                        if let Some(t) = current {
                            p.follow_terminal(t, ctx);
                        } else {
                            p.browser = Browser::default();
                            p.status = "No active SSH session".into();
                        }
                    }
                    ctx.notify();
                });
            }
        }
        if self.remote_open
            && let Some(panel) = &self.remote_panel
            && !panel.as_ref(ctx).tracking
        {
            panel.update(ctx, |p, _| p.tracking = true);
            ctx.spawn(
                async { tokio::time::sleep(Duration::from_millis(750)).await },
                |me, (), ctx| {
                    if let Some(panel) = &me.remote_panel {
                        panel.update(ctx, |p, _| p.tracking = false);
                    }
                    me.track_remote(ctx);
                },
            );
        }
    }
}

pub(super) struct Panel {
    tracking: bool,
    page: Page,
    library: Library,
    aliases: Vec<String>,
    selected: Option<Uuid>,
    editing: bool,
    confirm: bool,
    saving: bool,
    status: String,
    query: String,
    search: ViewHandle<EditorView>,
    fields: Vec<ViewHandle<EditorView>>,
    scroll: ClippedScrollStateHandle,
    buttons: std::cell::RefCell<Vec<MouseStateHandle>>,
    terminal: Option<Terminal>,
    browser: Browser,
    local: files::Local,
    jobs: Vec<Job>,
}

impl Entity for Panel {
    type Event = Request;
}

fn library_path() -> PathBuf {
    warp_core::paths::data_dir().join("remote_workspace.json")
}

impl Panel {
    pub(super) fn on_left(&self) -> bool {
        self.page == Page::Hosts
    }
    fn new(ctx: &mut ViewContext<Self>) -> Self {
        let search = ctx.add_typed_action_view(|ctx| {
            let mut editor = EditorView::single_line(Default::default(), ctx);
            editor.set_placeholder_text("Filter by name or group", ctx);
            editor
        });
        ctx.subscribe_to_view(&search, |me, editor, event, ctx| {
            if matches!(event, EditorEvent::Edited(_)) {
                me.query = editor.as_ref(ctx).buffer_text(ctx).to_lowercase();
                me.scroll.scroll_to(warpui::units::Pixels::zero());
                ctx.notify();
            }
        });
        let fields = (0..5)
            .map(|i| {
                ctx.add_typed_action_view(|ctx| {
                    let text = TextOptions::ui_text(None, Appearance::as_ref(ctx));
                    if i == 4 {
                        EditorView::new(
                            EditorOptions {
                                text,
                                soft_wrap: true,
                                enter_settings: EnterSettings {
                                    enter: EnterAction::InsertNewLineIfMultiLine,
                                    ..Default::default()
                                },
                                ..Default::default()
                            },
                            ctx,
                        )
                    } else {
                        EditorView::single_line(
                            SingleLineEditorOptions {
                                text,
                                ..Default::default()
                            },
                            ctx,
                        )
                    }
                })
            })
            .collect();
        let mut panel = Self {
            tracking: false,
            page: Page::Hosts,
            library: Library::default(),
            aliases: vec![],
            selected: None,
            editing: false,
            confirm: false,
            saving: false,
            status: String::new(),
            query: String::new(),
            search,
            fields,
            scroll: Default::default(),
            buttons: Default::default(),
            terminal: None,
            browser: Default::default(),
            local: Default::default(),
            jobs: vec![],
        };
        panel.reload(ctx);
        panel
    }

    fn reload(&mut self, ctx: &mut ViewContext<Self>) {
        self.saving = true;
        ctx.spawn(
            async {
                tokio::task::spawn_blocking(|| {
                    let aliases = dirs::home_dir()
                        .and_then(|home| std::fs::read_to_string(home.join(".ssh/config")).ok())
                        .map(|s| {
                            remote_hosts::aliases(&s)
                                .into_iter()
                                .map(|h| h.name().to_owned())
                                .collect()
                        })
                        .unwrap_or_default();
                    Library::load(&library_path()).map(|library| (library, aliases))
                })
                .await?
            },
            |me, result: anyhow::Result<(Library, Vec<String>)>, ctx| {
                me.saving = false;
                match result {
                    Ok((library, aliases)) => {
                        me.library = library;
                        me.aliases = aliases;
                        me.selected = None;
                        me.status.clear();
                        me.load_local_if_needed(ctx);
                    }
                    Err(e) => me.status = e.to_string(),
                }
                ctx.notify();
            },
        );
    }

    fn set_field(&self, index: usize, value: &str, ctx: &mut ViewContext<Self>) {
        self.fields[index].update(ctx, |editor, ctx| {
            editor.set_buffer_text_ignoring_undo(value, ctx)
        });
    }
    fn field(&self, index: usize, ctx: &AppContext) -> String {
        self.fields[index].as_ref(ctx).buffer_text(ctx)
    }
    fn host(&self) -> Option<&Profile> {
        self.library
            .hosts
            .iter()
            .find(|h| Some(h.id) == self.selected)
    }
    fn snippet(&self) -> Option<&Snippet> {
        self.library
            .commands
            .iter()
            .find(|c| Some(c.id) == self.selected)
    }

    fn change_page(&mut self, page: Page, ctx: &mut ViewContext<Self>) {
        ctx.emit(Request::Layout);
        self.page = page;
        self.selected = None;
        self.editing = false;
        self.confirm = false;
        self.status.clear();
        self.query.clear();
        self.scroll.scroll_to(warpui::units::Pixels::zero());
        if page != Page::Files {
            self.browser.follow = false;
        }
        self.search
            .update(ctx, |editor, ctx| editor.clear_buffer(ctx));
        if page == Page::Files {
            self.set_field(0, &self.browser.path, ctx);
            self.set_field(1, "", ctx);
            self.load_local_if_needed(ctx);
        }
    }

    fn edit(&mut self, ctx: &mut ViewContext<Self>) {
        self.editing = true;
        self.confirm = false;
        self.scroll.scroll_to(warpui::units::Pixels::zero());
        for index in 0..5 {
            self.set_field(index, "", ctx);
        }
        if let Some(h) = self.host() {
            self.set_field(0, &h.name, ctx);
            self.set_field(1, &h.address, ctx);
            self.set_field(2, &h.port.map(|p| p.to_string()).unwrap_or_default(), ctx);
            self.set_field(3, &h.group, ctx);
        } else if let Some(c) = self.snippet() {
            self.set_field(0, &c.name, ctx);
            self.set_field(1, &c.host, ctx);
            self.set_field(3, &c.group, ctx);
            self.set_field(4, &c.command, ctx);
        }
        ctx.focus(&self.fields[0]);
    }

    fn persist(&mut self, action: &Action, ctx: &mut ViewContext<Self>) -> anyhow::Result<()> {
        let mut next = self.library.clone();
        let id = self.selected.unwrap_or_else(Uuid::new_v4);
        if matches!(action, Action::Save) {
            let name = self.field(0, ctx).trim().to_owned();
            let group = self.field(3, ctx).trim().to_owned();
            if self.page == Page::Hosts {
                let port = self.field(2, ctx);
                let port = if port.trim().is_empty() {
                    None
                } else {
                    Some(port.trim().parse::<u16>()?)
                };
                let host = Profile {
                    id,
                    name,
                    group,
                    port,
                    address: self.field(1, ctx).trim().to_owned(),
                    favorite: self.host().is_some_and(|h| h.favorite),
                };
                host.validate()?;
                next.hosts.retain(|h| h.id != id);
                next.hosts.push(host);
            } else {
                next.commands.retain(|c| c.id != id);
                next.commands.push(Snippet {
                    id,
                    name,
                    group,
                    host: self.field(1, ctx).trim().to_owned(),
                    command: self.field(4, ctx),
                    favorite: self.snippet().is_some_and(|c| c.favorite),
                });
            }
        } else if matches!(action, Action::Pin) {
            next.open_on_start = !next.open_on_start;
        } else if matches!(action, Action::DualPane) {
            next.dual_pane = !next.dual_pane;
        } else if matches!(action, Action::Favorite) {
            if let Some(h) = next.hosts.iter_mut().find(|h| h.id == id) {
                h.favorite = !h.favorite;
            }
            if let Some(c) = next.commands.iter_mut().find(|c| c.id == id) {
                c.favorite = !c.favorite;
            }
        } else if self.confirm {
            next.hosts.retain(|h| h.id != id);
            next.commands.retain(|c| c.id != id);
        } else {
            return Ok(());
        }
        self.saving = true;
        let old = self.library.clone();
        ctx.spawn(
            async move {
                tokio::task::spawn_blocking(move || next.save(&library_path(), &old).map(|()| next))
                    .await?
            },
            move |me, result: anyhow::Result<Library>, ctx| {
                me.saving = false;
                match result {
                    Ok(lib) => {
                        me.library = lib;
                        me.editing = false;
                        me.confirm = false;
                        me.selected = Some(id);
                        me.status = "Saved".into();
                        me.load_local_if_needed(ctx);
                    }
                    Err(e) => me.status = e.to_string(),
                }
                ctx.notify();
            },
        );
        Ok(())
    }
}

impl TypedActionView for Panel {
    type Action = Action;
    fn handle_action(&mut self, action: &Action, ctx: &mut ViewContext<Self>) {
        if self.saving {
            return;
        }
        if matches!(action, Action::Page(_))
            && (self.editing || self.browser.editor.is_some() || self.browser.busy)
        {
            self.status = "Finish the current operation before switching pages".into();
            ctx.notify();
            return;
        }
        self.status.clear();
        match action {
            Action::Page(page) => self.change_page(*page, ctx),
            Action::Request(request) => ctx.emit(request.clone()),
            Action::Reload => self.reload(ctx),
            Action::Select(id) => {
                self.selected = Some(*id);
                self.confirm = false;
                self.set_field(2, "", ctx);
            }
            Action::New => {
                self.selected = None;
                self.edit(ctx);
            }
            Action::CopyAlias(alias) => {
                self.selected = None;
                self.edit(ctx);
                self.set_field(0, alias, ctx);
                self.set_field(1, alias, ctx);
            }
            Action::Edit => self.edit(ctx),
            Action::Cancel => {
                self.editing = false;
                self.confirm = false;
            }
            Action::Delete => self.confirm = true,
            Action::Pin | Action::DualPane | Action::Save | Action::Favorite | Action::Confirm => {
                if let Err(err) = self.persist(action, ctx) {
                    self.status = err.to_string();
                }
            }
            Action::Files(name, target) => {
                self.change_page(Page::Files, ctx);
                self.connect(name.clone(), target.clone(), ".".into(), false, ctx);
            }
            Action::File(action) => {
                if let Err(e) = self.file_action(action, ctx) {
                    self.status = e.to_string();
                }
            }
            Action::Transfer(i) => self.control_job(*i, ctx),
            Action::ClearFinished => self.jobs.retain(|job| !job.finished()),
            Action::Insert => {
                if let Some(c) = self.snippet() {
                    if !c.host.is_empty() && self.terminal.as_ref().is_none_or(|t| t.name != c.host)
                    {
                        self.status = "Switch to the assigned SSH session".into();
                    } else {
                        let mut text = c.command.clone();
                        if text.contains("{{file.path}}") {
                            let Some(path) = self.browser.selection_path() else {
                                self.status = "Select a remote file first".into();
                                ctx.notify();
                                return;
                            };
                            text = text.replace("{{file.path}}", &shell_words::quote(&path));
                        }
                        text = text.replace("{{arg}}", &shell_words::quote(&self.field(2, ctx)));
                        ctx.emit(if c.host.is_empty() {
                            Request::Insert(text)
                        } else {
                            Request::InsertForHost(text, c.host.clone())
                        });
                    }
                }
            }
        }
        ctx.notify();
    }
}
