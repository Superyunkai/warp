use std::cell::Cell;

use warp_core::ui::appearance::Appearance;
use warp_sftp::Target;
use warpui::elements::{
    ChildView, ClippedScrollable, ConstrainedBox, Container, CrossAxisAlignment, Fill, Flex,
    MainAxisSize, ParentElement, ScrollbarWidth, Shrinkable, Text,
};
use warpui::text_layout::ClipConfig;
use warpui::ui_components::button::ButtonVariant;
use warpui::ui_components::components::UiComponent;
use warpui::{AppContext, Element, SingletonEntity, View};

use super::{
    Action, Page, Panel, Request,
    drop_zone::DropZone,
    files::{Action as File, State},
};

type Widget = Box<dyn Element>;
struct Ui<'a> {
    panel: &'a Panel,
    appearance: &'a Appearance,
    index: Cell<usize>,
}

impl Ui<'_> {
    fn label(&self, text: impl Into<String>) -> Widget {
        Text::new_inline(
            text.into(),
            self.appearance.ui_font_family(),
            self.appearance.ui_font_size(),
        )
        .with_clip(ClipConfig::ellipsis())
        .with_color(self.appearance.theme().active_ui_text_color().into())
        .finish()
    }
    fn hint(&self, text: impl Into<String>) -> Widget {
        Container::new(
            Text::new(
                text.into(),
                self.appearance.ui_font_family(),
                self.appearance.ui_font_size() - 1.,
            )
            .with_color(self.appearance.theme().nonactive_ui_text_color().into())
            .finish(),
        )
        .with_vertical_padding(5.)
        .finish()
    }
    fn button(&self, label: impl Into<String>, action: Action) -> Widget {
        let index = self.index.get();
        self.index.set(index + 1);
        let mut handles = self.panel.buttons.borrow_mut();
        if index == handles.len() {
            handles.push(Default::default());
        }
        let selected = match &action {
            Action::Page(page) => self.panel.page == *page,
            Action::Select(id) => self.panel.selected == Some(*id),
            Action::File(File::Select(i)) => self.panel.browser.selected == Some(*i),
            _ => false,
        };
        let variant = if selected {
            ButtonVariant::Accent
        } else {
            ButtonVariant::Secondary
        };
        let button = self
            .appearance
            .ui_builder()
            .button(variant, handles[index].clone())
            .with_text_label(label.into())
            .build()
            .on_click(move |ctx, _, _| {
                ctx.dispatch_typed_action(action.clone());
            });
        Container::new(button.finish())
            .with_uniform_margin(1.)
            .finish()
    }
    fn row(&self, buttons: impl IntoIterator<Item = (&'static str, Action)>) -> Widget {
        let mut row = Flex::row().with_cross_axis_alignment(CrossAxisAlignment::Center);
        for (label, action) in buttons {
            row.add_child(self.button(label, action));
        }
        row.finish()
    }
    fn field(&self, index: usize, label: &str) -> Widget {
        let editor = &self.panel.fields[index];
        let field = if index == 4 {
            ConstrainedBox::new(
                Container::new(ChildView::new(editor).finish())
                    .with_uniform_padding(6.)
                    .with_background(self.appearance.theme().surface_2())
                    .finish(),
            )
            .with_height(170.)
            .finish()
        } else {
            self.appearance
                .ui_builder()
                .text_input(editor.clone())
                .build()
                .finish()
        };
        Flex::column()
            .with_main_axis_size(MainAxisSize::Min)
            .with_child(self.hint(label))
            .with_child(field)
            .finish()
    }
    fn library(&self, body: &mut Flex) {
        let p = self.panel;
        let hosts = p.page == Page::Hosts;
        if p.editing {
            body.add_child(self.field(0, "Name"));
            if hosts {
                body.add_child(self.field(1, "[user@]host or SSH alias"));
                body.add_child(self.field(2, "Port · blank uses SSH config"));
            } else {
                body.add_child(self.field(1, "Limit to user@hostname · blank for all"));
            }
            body.add_child(self.field(3, "Group"));
            if !hosts {
                body.add_child(self.field(4, "Command · {{arg}} or {{file.path}}"));
            }
            body.add_child(self.row([("Save", Action::Save), ("Cancel", Action::Cancel)]));
            return;
        }
        body.add_child(self.row([
            ("+ New", Action::New),
            ("Reload", Action::Reload),
            if hosts {
                ("SSH config", Action::Request(Request::Config))
            } else {
                ("Workflows", Action::Request(Request::Workflows))
            },
        ]));
        body.add_child(
            self.appearance
                .ui_builder()
                .text_input(p.search.clone())
                .build()
                .finish(),
        );
        let mut rows = Vec::new();
        if hosts {
            for h in &p.library.hosts {
                rows.push((!h.favorite, &h.group, &h.name, h.id, &h.address));
            }
        } else {
            for c in &p.library.commands {
                rows.push((!c.favorite, &c.group, &c.name, c.id, &c.command));
            }
        }
        rows.sort();
        let mut section = String::new();
        for (regular, group, name, id, detail) in rows {
            if !format!("{name} {group} {detail}")
                .to_lowercase()
                .contains(&p.query)
            {
                continue;
            }
            let title = if !regular {
                "★ Favorites"
            } else if group.is_empty() {
                "Ungrouped"
            } else {
                group
            };
            if section != title {
                body.add_child(self.hint(title));
                section = title.to_owned();
            }
            body.add_child(self.button(name, Action::Select(id)));
            if p.selected != Some(id) {
                continue;
            }
            body.add_child(self.hint(detail));
            if p.confirm {
                body.add_child(self.row([
                    ("Confirm delete", Action::Confirm),
                    ("Cancel", Action::Cancel),
                ]));
                continue;
            }
            if let Some(host) = p.host()
                && let Ok(command) = host.ssh()
            {
                let target = Target::Host {
                    address: host.address.clone(),
                    port: host.port,
                };
                body.add_child(self.row([
                    ("Connect", Action::Request(Request::Connect(command))),
                    ("Files", Action::Files(host.name.clone(), target)),
                ]));
            }
            if let Some(c) = p.snippet() {
                if !c.host.is_empty() {
                    body.add_child(self.hint(format!("Target: {}", c.host)));
                }
                if c.command.contains("{{arg}}") {
                    body.add_child(self.field(2, "Argument"));
                }
                body.add_child(self.button("Insert into terminal", Action::Insert));
            }
            body.add_child(self.row([
                ("Edit", Action::Edit),
                (
                    if regular { "Favorite" } else { "Unfavorite" },
                    Action::Favorite,
                ),
                ("Delete", Action::Delete),
            ]));
        }
        if hosts {
            body.add_child(self.button(
                if p.library.open_on_start {
                    "✓ Open on startup"
                } else {
                    "Open on startup"
                },
                Action::Pin,
            ));
            body.add_child(self.hint("From ~/.ssh/config"));
            for alias in p
                .aliases
                .iter()
                .filter(|s| s.to_lowercase().contains(&p.query))
            {
                let target = Target::Host {
                    address: alias.clone(),
                    port: None,
                };
                body.add_child(
                    Flex::row()
                        .with_child(
                            Shrinkable::new(
                                1.,
                                self.button(
                                    alias,
                                    Action::Request(Request::Connect(format!("ssh {alias}"))),
                                ),
                            )
                            .finish(),
                        )
                        .with_child(self.button("Files", Action::Files(alias.clone(), target)))
                        .with_child(self.button("+", Action::CopyAlias(alias.clone())))
                        .finish(),
                );
            }
        }
    }
    fn files(&self, body: &mut Flex) {
        let b = &self.panel.browser;
        if b.busy {
            body.add_child(self.hint("Working…"));
            return;
        }
        if let Some((path, _)) = &b.editor {
            body.add_child(self.field(4, path));
            body.add_child(self.row([
                ("Save", Action::File(File::Save)),
                ("Cancel", Action::File(File::Cancel)),
            ]));
            return;
        }
        body.add_child(self.row([
            ("Follow SSH", Action::Request(Request::ActiveFiles)),
            (
                if self.panel.library.dual_pane {
                    "Hide local"
                } else {
                    "Show local"
                },
                Action::DualPane,
            ),
        ]));
        if b.target.is_none() {
            body.add_child(self.hint("Or choose a host → Files for a separate SFTP session."));
            return;
        }
        body.add_child(self.hint(format!(
            "{} · {}",
            b.name,
            if b.follow { "Following" } else { "Pinned" }
        )));
        body.add_child(self.field(0, "Remote path"));
        body.add_child(self.row([
            ("Go", Action::File(File::Go)),
            ("Up", Action::File(File::Up)),
            ("Refresh", Action::File(File::Refresh)),
            ("Disconnect", Action::File(File::Disconnect)),
        ]));
        if b.path.is_empty() {
            return;
        }
        body.add_child(self.row([
            ("Upload", Action::File(File::Upload)),
            (
                if b.hidden {
                    "Hide dotfiles"
                } else {
                    "Dotfiles"
                },
                Action::File(File::Hidden),
            ),
            ("Insert cd", Action::File(File::Cd)),
        ]));
        body.add_child(self.field(1, "Name · create or rename"));
        body.add_child(self.row([
            ("+ Folder", Action::File(File::Mkdir)),
            ("+ File", Action::File(File::Create)),
        ]));
        if let Some(e) = b.entry() {
            body.add_child(self.hint(format!(
                "{} · {} bytes · {:o}",
                e.name,
                e.size,
                e.mode.unwrap_or_default() & 0o777
            )));
            if b.confirm {
                body.add_child(self.row([
                    ("Confirm delete", Action::File(File::Confirm)),
                    ("Cancel", Action::File(File::Cancel)),
                ]));
            } else {
                if !e.directory && !e.symlink {
                    body.add_child(self.row([
                        ("Download", Action::File(File::Download)),
                        ("Edit text", Action::File(File::Edit)),
                    ]));
                    if self.panel.library.dual_pane {
                        body.add_child(self.button(
                            "← Download to local folder",
                            Action::File(File::DownloadHere),
                        ));
                    }
                }
                body.add_child(self.row([
                    ("Rename", Action::File(File::Rename)),
                    ("Delete", Action::File(File::Delete)),
                    ("Insert path", Action::File(File::Insert)),
                ]));
            }
        }
        body.add_child(self.hint("Drop files to upload · click folder twice to open"));
        body.add_child(
            self.appearance
                .ui_builder()
                .text_input(self.panel.search.clone())
                .build()
                .finish(),
        );
        for (i, e) in b.entries.iter().enumerate() {
            if (!b.hidden && e.name.starts_with('.'))
                || !e.name.to_lowercase().contains(&self.panel.query)
            {
                continue;
            }
            let prefix = if e.directory {
                "▸"
            } else if e.symlink {
                "↗"
            } else {
                "·"
            };
            body.add_child(self.button(
                format!("{prefix}  {}", e.name),
                Action::File(File::Select(i)),
            ));
        }
    }
}

impl View for Panel {
    fn ui_name() -> &'static str {
        "RemoteWorkspace"
    }
    fn render(&self, app: &AppContext) -> Widget {
        let appearance = Appearance::as_ref(app);
        let theme = appearance.theme();
        let ui = Ui {
            panel: self,
            appearance,
            index: Cell::new(0),
        };
        let mut body = Flex::column()
            .with_main_axis_size(MainAxisSize::Min)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        match self.page {
            Page::Hosts | Page::Commands => ui.library(&mut body),
            Page::Files => ui.files(&mut body),
            Page::Transfers => {
                body.add_child(ui.button("Clear finished", Action::ClearFinished));
                for (i, job) in self.jobs.iter().enumerate() {
                    body.add_child(ui.hint(format!(
                        "{} {}:{}\n{}\n{}",
                        if job.upload { "↑" } else { "↓" },
                        job.host,
                        job.remote,
                        job.local.display(),
                        job.label()
                    )));
                    match job.state {
                        State::Done => {}
                        State::Failed(_) => body.add_child(ui.button("Retry", Action::Transfer(i))),
                        _ => body.add_child(ui.button("Cancel", Action::Transfer(i))),
                    }
                }
            }
        }
        let scroll = ClippedScrollable::vertical(
            self.scroll.clone(),
            body.finish(),
            ScrollbarWidth::Auto,
            theme.nonactive_ui_text_color().into(),
            theme.active_ui_text_color().into(),
            Fill::None,
        )
        .with_overlayed_scrollbar()
        .finish();
        let mut column = Flex::column().with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        column.add_child(
            Flex::row()
                .with_child(Shrinkable::new(1., ui.label("Remote Workspace")).finish())
                .with_child(ui.button("×", Action::Request(Request::Close)))
                .finish(),
        );
        column.add_child(ui.row([
            ("Hosts", Action::Page(Page::Hosts)),
            ("Files", Action::Page(Page::Files)),
            ("Commands", Action::Page(Page::Commands)),
            ("Transfers", Action::Page(Page::Transfers)),
        ]));
        if let Some(t) = &self.terminal {
            column.add_child(ui.label(format!("SSH · {}", t.name)));
        }
        if !self.status.is_empty() {
            column.add_child(ui.hint(&self.status));
        }
        column.add_child(warpui::elements::Expanded::new(1., scroll).finish());
        if self.page != Page::Transfers && !self.jobs.is_empty() {
            column.add_child(ui.button(
                format!(
                    "Transfers · {} active / {} total",
                    self.jobs.iter().filter(|j| !j.finished()).count(),
                    self.jobs.len()
                ),
                Action::Page(Page::Transfers),
            ));
        }
        let panel = ConstrainedBox::new(
            Container::new(column.finish())
                .with_background(theme.surface_1())
                .with_uniform_padding(10.)
                .finish(),
        )
        .with_width(344.)
        .finish();
        let panel: Widget = if self.page == Page::Files
            && !self.browser.path.is_empty()
            && self.browser.editor.is_none()
        {
            Box::new(DropZone(panel))
        } else {
            panel
        };
        if self.page != Page::Files || !self.library.dual_pane || self.browser.editor.is_some() {
            return panel;
        }
        let mut local = Flex::column()
            .with_main_axis_size(MainAxisSize::Min)
            .with_cross_axis_alignment(CrossAxisAlignment::Stretch);
        local.add_child(ui.hint(format!("Local · {}", self.local.path.display())));
        if let Some(parent) = self.local.path.parent() {
            local.add_child(ui.button(
                "↑ Parent folder",
                Action::File(File::LocalDir(parent.to_owned())),
            ));
        }
        local.add_child(ui.button(
            "Refresh",
            Action::File(File::LocalDir(self.local.path.clone())),
        ));
        local.add_child(ui.hint("Click a file to upload →"));
        for (directory, path) in &self.local.entries {
            let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !self.browser.hidden && name.starts_with('.') {
                continue;
            }
            let (prefix, action) = if *directory {
                ("▸", File::LocalDir(path.clone()))
            } else {
                ("→", File::UploadLocal(path.clone()))
            };
            local.add_child(ui.button(format!("{prefix} {name}"), Action::File(action)));
        }
        let local = ClippedScrollable::vertical(
            self.local.scroll.clone(),
            local.finish(),
            ScrollbarWidth::Auto,
            theme.nonactive_ui_text_color().into(),
            theme.active_ui_text_color().into(),
            Fill::None,
        )
        .with_overlayed_scrollbar()
        .finish();
        Flex::row()
            .with_main_axis_size(MainAxisSize::Min)
            .with_child(ConstrainedBox::new(local).with_width(235.).finish())
            .with_child(panel)
            .finish()
    }
}
