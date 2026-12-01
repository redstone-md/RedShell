//! Every user-invocable command, declared once.
//!
//! The table drives the GPUI actions, default keybindings, the command
//! palette and `[keybindings]` overrides in `config.toml`. Adding a command
//! is one line here plus one arm in `Workspace::run_command`.

use std::collections::BTreeMap;

use gpui::{App, KeyBinding};

/// Static command metadata.
#[derive(Debug, Clone, Copy)]
pub struct CommandDef {
    pub id: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    /// Default keystrokes on macOS and on Linux/Windows.
    pub mac: Option<&'static str>,
    pub other: Option<&'static str>,
}

impl CommandDef {
    pub fn default_key(&self) -> Option<&'static str> {
        if cfg!(target_os = "macos") { self.mac } else { self.other }
    }
}

/// Runs any command by id; used for plugin commands bound in `[keybindings]`.
#[derive(Clone, PartialEq, Debug, Default, gpui::Action)]
#[action(namespace = redshell, no_json)]
pub struct RunCommand {
    pub id: String,
}

/// Implemented by the view that executes commands.
pub trait CommandTarget: 'static + Sized {
    fn run_command(&mut self, id: &str, window: &mut gpui::Window, cx: &mut gpui::Context<Self>);
}

macro_rules! commands {
    ($($action:ident => $id:literal, $cat:literal, $title:literal, $mac:expr, $other:expr;)*) => {
        gpui::actions!(redshell, [$($action),*]);

        pub const COMMANDS: &[CommandDef] = &[
            $(CommandDef { id: $id, category: $cat, title: $title, mac: $mac, other: $other },)*
        ];

        /// The action registered for a command id. Ids that aren't built in
        /// (plugin commands, `<plugin>.<command>`) map to [`RunCommand`].
        pub fn action_for(id: &str) -> Option<Box<dyn gpui::Action>> {
            match id {
                $($id => Some(Box::new($action)),)*
                other if other.contains('.') => Some(Box::new(RunCommand { id: other.to_owned() })),
                _ => None,
            }
        }

        /// Routes every command action on `el` to [`CommandTarget::run_command`].
        pub fn register_actions<T: CommandTarget, E: gpui::InteractiveElement>(el: E, cx: &mut gpui::Context<T>) -> E {
            el $(.on_action(cx.listener(|this: &mut T, _: &$action, window, cx| this.run_command($id, window, cx))))*
                .on_action(cx.listener(|this: &mut T, action: &RunCommand, window, cx| this.run_command(&action.id, window, cx)))
        }
    };
}

commands! {
    NewTab => "tab.new", "Tab", "New Tab", Some("cmd-t"), Some("ctrl-shift-t");
    CloseTab => "tab.close", "Tab", "Close Tab", Some("cmd-w"), Some("ctrl-shift-w");
    DuplicateTab => "tab.duplicate", "Tab", "Duplicate Tab", None, None;
    RenameTab => "tab.rename", "Tab", "Rename Tab…", Some("cmd-shift-r"), Some("ctrl-shift-r");
    NextTab => "tab.next", "Tab", "Next Tab", Some("cmd-shift-]"), Some("ctrl-tab");
    PrevTab => "tab.prev", "Tab", "Previous Tab", Some("cmd-shift-["), Some("ctrl-shift-tab");
    MoveTabLeft => "tab.move_left", "Tab", "Move Tab Left", None, Some("ctrl-shift-pageup");
    MoveTabRight => "tab.move_right", "Tab", "Move Tab Right", None, Some("ctrl-shift-pagedown");
    ActivateTab1 => "tab.activate_1", "Tab", "Go to Tab 1", Some("cmd-1"), Some("alt-1");
    ActivateTab2 => "tab.activate_2", "Tab", "Go to Tab 2", Some("cmd-2"), Some("alt-2");
    ActivateTab3 => "tab.activate_3", "Tab", "Go to Tab 3", Some("cmd-3"), Some("alt-3");
    ActivateTab4 => "tab.activate_4", "Tab", "Go to Tab 4", Some("cmd-4"), Some("alt-4");
    ActivateTab5 => "tab.activate_5", "Tab", "Go to Tab 5", Some("cmd-5"), Some("alt-5");
    ActivateTab6 => "tab.activate_6", "Tab", "Go to Tab 6", Some("cmd-6"), Some("alt-6");
    ActivateTab7 => "tab.activate_7", "Tab", "Go to Tab 7", Some("cmd-7"), Some("alt-7");
    ActivateTab8 => "tab.activate_8", "Tab", "Go to Tab 8", Some("cmd-8"), Some("alt-8");
    ActivateTab9 => "tab.activate_9", "Tab", "Go to Last Tab", Some("cmd-9"), Some("alt-9");
    SplitRight => "pane.split_right", "Pane", "Split Right", Some("cmd-d"), Some("ctrl-shift-d");
    SplitDown => "pane.split_down", "Pane", "Split Down", Some("cmd-shift-d"), Some("ctrl-shift-alt-d");
    FocusNextPane => "pane.focus_next", "Pane", "Focus Next Pane", Some("cmd-]"), Some("ctrl-shift-]");
    FocusPrevPane => "pane.focus_prev", "Pane", "Focus Previous Pane", Some("cmd-["), Some("ctrl-shift-[");
    ClosePane => "pane.close", "Pane", "Close Pane", Some("cmd-alt-w"), Some("ctrl-shift-alt-w");
    CommandPalette => "palette.commands", "View", "Command Palette", Some("cmd-shift-p"), Some("ctrl-shift-p");
    LaunchPalette => "palette.launch", "Launch", "Open Profile…", Some("cmd-o"), Some("ctrl-shift-o");
    LaunchAgent => "agent.launch", "Launch", "Launch AI Agent…", Some("cmd-shift-i"), Some("ctrl-shift-i");
    ConnectSsh => "ssh.connect", "Launch", "Connect to SSH Host…", Some("cmd-shift-s"), Some("ctrl-shift-s");
    SelectTheme => "theme.select", "Appearance", "Select Theme…", Some("cmd-k cmd-t"), Some("ctrl-k ctrl-t");
    ImportTheme => "theme.import_clipboard", "Appearance", "Import tweakcn Theme from Clipboard", None, None;
    InsertSnippet => "snippet.insert", "Terminal", "Insert Snippet…", Some("cmd-shift-e"), Some("ctrl-shift-e");
    SearchSessions => "session.search", "History", "Search All Sessions…", Some("cmd-shift-f"), Some("ctrl-shift-f");
    BrowseHistory => "session.history", "History", "Browse Session History…", Some("cmd-shift-h"), Some("ctrl-shift-h");
    ExportSession => "session.export", "History", "Export Session (asciicast)", None, None;
    RestartSession => "session.restart", "Terminal", "Restart Session", None, None;
    ClearScrollback => "terminal.clear", "Terminal", "Clear Scrollback", Some("cmd-k"), Some("ctrl-shift-k");
    Copy => "terminal.copy", "Terminal", "Copy", Some("cmd-c"), Some("ctrl-shift-c");
    Paste => "terminal.paste", "Terminal", "Paste", Some("cmd-v"), Some("ctrl-shift-v");
    SelectAll => "terminal.select_all", "Terminal", "Select All", Some("cmd-a"), Some("ctrl-shift-a");
    ScrollPageUp => "terminal.page_up", "Terminal", "Scroll Page Up", Some("shift-pageup"), Some("shift-pageup");
    ScrollPageDown => "terminal.page_down", "Terminal", "Scroll Page Down", Some("shift-pagedown"), Some("shift-pagedown");
    ScrollToTop => "terminal.scroll_top", "Terminal", "Scroll to Top", Some("cmd-home"), Some("ctrl-shift-home");
    ScrollToBottom => "terminal.scroll_bottom", "Terminal", "Scroll to Bottom", Some("cmd-end"), Some("ctrl-shift-end");
    Find => "terminal.find", "Terminal", "Find in Terminal…", Some("cmd-f"), Some("ctrl-shift-g");
    FindNext => "terminal.find_next", "Terminal", "Find Next (Older)", Some("cmd-g"), None;
    FindPrev => "terminal.find_prev", "Terminal", "Find Previous (Newer)", Some("cmd-shift-g"), None;
    PrevPrompt => "terminal.prev_prompt", "Terminal", "Jump to Previous Prompt", Some("cmd-up"), Some("ctrl-shift-z");
    NextPrompt => "terminal.next_prompt", "Terminal", "Jump to Next Prompt", Some("cmd-down"), Some("ctrl-shift-x");
    ZoomIn => "view.zoom_in", "View", "Increase Font Size", Some("cmd-="), Some("ctrl-=");
    ZoomOut => "view.zoom_out", "View", "Decrease Font Size", Some("cmd--"), Some("ctrl--");
    ZoomReset => "view.zoom_reset", "View", "Reset Font Size", Some("cmd-0"), Some("ctrl-0");
    ToggleSidebar => "view.toggle_sidebar", "View", "Toggle Sidebar", Some("cmd-b"), Some("ctrl-shift-b");
    ToggleFullscreen => "view.toggle_fullscreen", "View", "Toggle Fullscreen", Some("cmd-ctrl-f"), Some("f11");
    OpenSettings => "settings.open", "Settings", "Open Settings", Some("cmd-,"), Some("ctrl-,");
    EditConfig => "settings.edit_file", "Settings", "Edit config.toml", None, None;
    ReloadConfig => "settings.reload", "Settings", "Reload Configuration", None, None;
    OpenConfigDir => "settings.reveal", "Settings", "Reveal Config Folder", None, None;
    ManageMux => "mux.manage", "Multiplexer", "Manage tmux / screen Sessions…", Some("cmd-shift-m"), Some("ctrl-shift-m");
    AttachNative => "mux.attach_native", "Multiplexer", "Attach tmux Session Natively…", None, None;
    ShowPlugins => "plugins.list", "Plugins", "Show Loaded Plugins", None, None;
    NewWindow => "app.new_window", "App", "New Window", Some("cmd-n"), Some("ctrl-shift-n");
    CheckForUpdates => "app.check_updates", "App", "Check for Updates", None, None;
    Quit => "app.quit", "App", "Quit RedShell", Some("cmd-q"), Some("ctrl-shift-q");
}

/// Default bindings merged with the user's `[keybindings]` table.
/// A user entry with an empty command removes the default for that key.
pub fn keymap(overrides: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> =
        COMMANDS.iter().filter_map(|c| c.default_key().map(|k| (k.to_owned(), c.id.to_owned()))).collect();
    for (key, id) in overrides {
        if id.is_empty() {
            map.remove(key);
        } else {
            map.retain(|_, v| v != id);
            map.insert(key.clone(), id.clone());
        }
    }
    map
}

/// The binding shown in the UI for a command.
pub fn key_for(id: &str, keymap: &BTreeMap<String, String>) -> Option<String> {
    keymap.iter().find(|(_, v)| v.as_str() == id).map(|(k, _)| k.clone())
}

/// (Re)installs keybindings.
pub fn install_keybindings(cx: &mut App, overrides: &BTreeMap<String, String>) {
    cx.clear_key_bindings();
    let mut bindings = Vec::new();
    for (key, id) in keymap(overrides) {
        let Some(action) = action_for(&id) else {
            log::warn!("keybinding `{key}`: unknown command `{id}`");
            continue;
        };
        match KeyBinding::load(
            &key,
            action,
            Some(gpui::KeyBindingContextPredicate::parse("Workspace").unwrap().into()),
            false,
            None,
            &gpui::DummyKeyboardMapper,
        ) {
            Ok(b) => bindings.push(b),
            Err(err) => log::warn!("keybinding `{key}`: {err:?}"),
        }
    }
    bindings.extend(redshell_ui::TextInput::key_bindings());
    cx.bind_keys(bindings);
}
