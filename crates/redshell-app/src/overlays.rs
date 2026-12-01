//! The overlays commands open (pickers, rename, settings, the multiplexer
//! manager), each with the handler of its events.
//!
//! This is a child module of `workspace` so it can manage the overlay
//! directly.

use super::*;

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
        let items = Self::profile_items(profiles);
        self.open_picker(PickerKind::Launch, title, placeholder, items, None, window, cx);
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
        let Some(tab) = self.tabs.get(self.active) else { return };
        let tab_id = tab.id;
        let current = tab.title(cx);
        let input = cx.new(|cx| {
            let mut i = TextInput::new(cx).placeholder("Tab title (empty = automatic)");
            i.set_value(current, cx);
            i.select_all(cx);
            i
        });
        input.read(cx).focus(window);
        let sub = cx.subscribe_in(&input, window, |this, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Submit => {
                let title = input.read(cx).value().trim().to_owned();
                if let Some(Overlay::Rename(_, tab_id)) = this.overlay {
                    this.rename_tab(tab_id, &title, window, cx);
                }
                this.close_overlay(window, cx);
            }
            InputEvent::Cancel => this.close_overlay(window, cx),
            _ => {}
        });
        self.set_overlay(Overlay::Rename(input, tab_id), Some(sub), cx);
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
        });
        self.set_overlay(Overlay::Settings(view), Some(sub), cx);
    }

    pub(super) fn open_plugin_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| PluginList::new(window, cx));
        let sub =
            cx.subscribe_in(&view, window, |this, _, _: &DismissEvent, window, cx| this.close_overlay(window, cx));
        self.set_overlay(Overlay::Plugins(view), Some(sub), cx);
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
        self.set_overlay(Overlay::Mux(view), Some(sub), cx);
    }
}
