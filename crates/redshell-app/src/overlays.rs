//! The overlays commands open (pickers, rename, settings, the multiplexer
//! manager), each with the handler of its events.
//!
//! This is a child module of `workspace` so it can manage the overlay
//! directly.

use redshell_remote::TunnelState;

use super::*;
use crate::tunnels::Tunnels;

impl Workspace {
    /// The command palette: built-in commands, then plugin commands.
    pub(super) fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = self.command_items(cx);
        self.open_picker(PickerKind::Commands, "Commands", "Type a command…", items, None, window, cx);
    }

    /// A picker of launch profiles: all of them, or those of one `kind`.
    pub(super) fn open_profile_picker(
        &mut self,
        kind: Option<LaunchKind>,
        title: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = cx.global::<AppState>();
        let profiles = match kind {
            Some(kind) => state.profiles_of(kind).cloned().collect(),
            None => state.all_profiles().to_vec(),
        };
        let items = Self::profile_items(profiles, cx);
        self.open_picker(PickerKind::Launch, title, placeholder, items, None, window, cx);
    }

    /// The SSH hosts, to connect to (`PickerKind::SshHosts`), to edit
    /// (`PickerKind::EditHost`) or to browse (`PickerKind::FileHosts`).
    pub(super) fn open_host_picker(&mut self, kind: PickerKind, window: &mut Window, cx: &mut Context<Self>) {
        let hosts = cx.global::<AppState>().profiles_of(LaunchKind::Ssh).cloned().collect();
        let items = Self::profile_items(hosts, cx);
        let (title, placeholder) = match kind {
            PickerKind::EditHost => ("Edit SSH host", "Host to edit…"),
            PickerKind::FileHosts => ("Browse files", "Host to browse…"),
            _ => ("SSH hosts", "Connect to…"),
        };
        self.open_picker(kind, title, placeholder, items, None, window, cx);
    }

    /// Every port forward of every host with its tunnel's state. Enter
    /// starts or stops the tunnel and leaves the picker open, so the state
    /// can be watched as it changes.
    pub(super) fn open_tunnel_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = Self::tunnel_items(cx);
        self.open_picker(PickerKind::Tunnels, "SSH tunnels", "Start or stop a tunnel…", items, None, window, cx);
    }

    /// Picker rows of the tunnels: the forward, its host and route, its state.
    fn tunnel_items(cx: &App) -> Vec<PickerItem> {
        Tunnels::entries(cx)
            .into_iter()
            .map(|entry| {
                // The title is the kind and route, unless the forward has a label.
                let mut subtitle = match entry.forward.label {
                    Some(_) => format!("{} · {} {}", entry.key.host, entry.forward.kind.label(), entry.forward.route()),
                    None => entry.key.host.clone(),
                };
                if let TunnelState::Failed(reason) = &entry.state {
                    subtitle = format!("{subtitle} · {reason}");
                }
                let variant = match entry.state {
                    TunnelState::Up => BadgeVariant::Success,
                    TunnelState::Failed(_) => BadgeVariant::Destructive,
                    TunnelState::Starting | TunnelState::Stopped => BadgeVariant::Secondary,
                };
                PickerItem {
                    id: entry.key.id(),
                    icon: Some(IconName::ArrowRightLeft),
                    title: entry.forward.title(),
                    subtitle,
                    badge: Some((entry.state.label().to_owned(), variant)),
                    ..Default::default()
                }
            })
            .collect()
    }

    /// Starts or stops the tunnel picked as `id`.
    pub(super) fn toggle_tunnel(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(entry) = Tunnels::entries(cx).into_iter().find(|e| e.key.id() == id) {
            Tunnels::toggle(&entry.key, cx);
        }
    }

    /// Shows the tunnels' current states in an open tunnel picker.
    pub(super) fn refresh_tunnel_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(Overlay::Picker(picker)) = &self.overlay
            && picker.read(cx).kind == PickerKind::Tunnels
        {
            let items = Self::tunnel_items(cx);
            picker.update(cx, |picker, cx| picker.set_items(items, cx));
        }
    }

    /// The SSH host editor, for the host `name` or a new one.
    pub(super) fn open_host_editor(&mut self, name: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let book = HostBook::load(cx);
        let source = name.and_then(|name| book.source(name)).unwrap_or(Source::New);
        let view = cx.new(|cx| HostEditor::new(book, source, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &HostEditorEvent, window, cx| {
            this.close_overlay(window, cx);
            match ev {
                HostEditorEvent::Close => {}
                HostEditorEvent::Saved { name, then: AfterSave::Connect } => this.connect_host(name, window, cx),
                HostEditorEvent::Saved { name, then: AfterSave::InstallKey } => {
                    this.install_key(name, false, window, cx)
                }
                HostEditorEvent::Saved { then: AfterSave::Nothing, .. } => {}
                HostEditorEvent::Remove { name, reset } => {
                    this.confirm_remove_host(name.clone(), *reset, true, window, cx)
                }
            }
        });
        self.set_overlay(Overlay::HostEditor(view), Some(sub), window, cx);
    }

    /// Opens a tab connected to SSH host `name`.
    pub(super) fn connect_host(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let profile = cx.global::<AppState>().profiles_of(LaunchKind::Ssh).find(|p| p.name == name).cloned();
        if let Some(profile) = profile {
            self.open_profile(profile, window, cx);
        }
    }

    /// Asks before deleting the saved host `name` (`reset`: handing it back
    /// to its `~/.ssh/config` entry); cancelling goes back to its editor
    /// when it was asked from there.
    pub(super) fn confirm_remove_host(
        &mut self,
        name: String,
        reset: bool,
        from_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (title, body, label) = if reset {
            (
                format!("Reset “{name}” to ~/.ssh/config?"),
                "The changes kept in RedShell are dropped and the host connects as the file says.",
                "Reset",
            )
        } else {
            (format!("Delete “{name}”?"), "The host is removed from your RedShell settings.", "Delete host")
        };
        self.confirm(title, body, label, ConfirmAction::DeleteHost { name, from_editor }, None, window, cx);
    }

    /// The theme picker; highlighting a theme previews it.
    pub(super) fn open_theme_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = cx
            .global::<AppState>()
            .themes
            .iter()
            .map(|th| PickerItem {
                id: th.id.clone(),
                icon: Some(if th.is_dark() { IconName::Moon } else { IconName::Sun }),
                title: th.name.clone(),
                subtitle: format!("{} · {}", if th.is_dark() { "dark" } else { "light" }, th.source),
                ..Default::default()
            })
            .collect();
        let current = cx.theme().theme.id.clone();
        self.open_picker(
            PickerKind::Themes,
            "Themes (live preview)",
            "Search themes…",
            items,
            Some(current),
            window,
            cx,
        );
    }

    /// The snippets plugins contributed, to type into the active pane.
    pub(super) fn open_snippet_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = cx
            .global::<AppState>()
            .plugins
            .contributions()
            .snippets
            .iter()
            .map(|s| PickerItem {
                id: s.name.clone(),
                icon: Some(IconName::Scissors),
                title: s.name.clone(),
                subtitle: s.text.clone(),
                ..Default::default()
            })
            .collect();
        self.open_picker(PickerKind::Snippets, "Snippets", "Insert into the terminal…", items, None, window, cx);
    }

    /// The session history browser, or a hint when recording is off.
    pub(super) fn open_history_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if cx.global::<AppState>().history.is_none() {
            return self.history_disabled_toast(cx);
        }
        let items = self.history_items(cx);
        self.open_picker(PickerKind::History, "Session history", "Filter sessions…", items, None, window, cx);
    }

    /// Asks for a new title of the active tab (empty: automatic again).
    pub(super) fn open_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A server session's tab is named by naming the session, for every device.
        let remote = self.active_view().and_then(|v| redshell_app::remote::SessionRef::parse(&v.read(cx).profile.id));
        if let Some(target) = remote {
            return self.open_rename_remote(target, window, cx);
        }
        let Some(tab) = self.tabs.get(self.active) else { return };
        let (tab_id, current) = (tab.id, tab.title(cx));
        self.ask_name(Renaming::Tab(tab_id), current, "Tab title (empty = automatic)", window, cx);
    }

    /// Asks for a new name of server session `target`.
    pub(super) fn open_rename_remote(
        &mut self,
        target: redshell_app::remote::SessionRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let server = crate::servers::Servers::get(&target.server, cx);
        let session = server.and_then(|s| s.session(&target.session));
        let current = session.map(crate::servers::Server::session_title).unwrap_or_default();
        self.ask_name(Renaming::Session(target), current, "Session name (empty = its title)", window, cx);
    }

    /// The rename dialog for `renaming`, starting from `current`.
    fn ask_name(
        &mut self,
        renaming: Renaming,
        current: String,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx).placeholder(placeholder);
            i.set_value(current, cx);
            i.select_all(cx);
            i
        });
        input.read(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                let name = input.read(cx).value().trim().to_owned();
                match this.overlay.as_ref() {
                    Some(Overlay::Rename(_, Renaming::Tab(tab_id))) => this.rename_tab(*tab_id, &name, window, cx),
                    Some(Overlay::Rename(_, Renaming::Session(target))) => {
                        this.rename_remote(target.clone(), &name, cx)
                    }
                    _ => {}
                }
                this.close_overlay(window, cx);
            }
            InputEvent::Cancel => this.close_overlay(window, cx),
            _ => {}
        });
        self.set_overlay(Overlay::Rename(input, renaming), Some(sub), window, cx);
    }

    /// Gives tab `tab_id` the name `title`, or its automatic title back when
    /// empty. The name is saved with the open tabs, and also becomes the
    /// title of the active pane's recording in the history.
    fn rename_tab(&mut self, tab_id: usize, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else { return };
        tab.name = (!title.is_empty()).then(|| title.to_owned());
        let session = tab.active.read(cx).session;
        if let Some(h) = &cx.global::<AppState>().history
            && !title.is_empty()
        {
            let _ = h.rename(session, title);
        }
        self.persist(window, cx);
    }

    pub(super) fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| SettingsView::new(window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &SettingsEvent, window, cx| match ev {
            SettingsEvent::Close => this.close_overlay(window, cx),
            SettingsEvent::EditFile => {
                this.close_overlay(window, cx);
                this.run_command("settings.edit_file", window, cx);
            }
            SettingsEvent::ImportTheme => this.import_theme_from_clipboard(cx),
            SettingsEvent::RevealConfig => this.run_command("settings.reveal", window, cx),
            SettingsEvent::Notice(title, detail) => this.toasts.push(ToastKind::Info, title.clone(), detail.clone()),
        });
        self.set_overlay(Overlay::Settings(view), Some(sub), window, cx);
    }

    pub(super) fn open_plugin_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| PluginList::new(window, cx));
        let sub =
            cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| this.close_overlay(window, cx));
        self.set_overlay(Overlay::Plugins(view), Some(sub), window, cx);
    }

    /// The tmux / screen session manager. It lists the local sessions as it
    /// opens, for the sidebar too.
    pub(super) fn open_mux_manager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| MuxManager::new(window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &MuxEvent, window, cx| match ev {
            MuxEvent::Attach(profile) => {
                this.close_overlay(window, cx);
                this.open_profile(profile.clone(), window, cx);
            }
            MuxEvent::RequestKill { target, session } => {
                this.close_overlay(window, cx);
                this.confirm(
                    format!("Kill session “{session}”?"),
                    KILL_STOPS_PROGRAMS,
                    "Kill session",
                    ConfirmAction::KillMux { target: target.clone(), session: session.clone() },
                    None,
                    window,
                    cx,
                );
            }
            MuxEvent::AttachNative { target, session } => {
                this.close_overlay(window, cx);
                this.attach_native(target, session, window, cx);
            }
            MuxEvent::Close => this.close_overlay(window, cx),
        });
        self.set_overlay(Overlay::Mux(view), Some(sub), window, cx);
    }
}
