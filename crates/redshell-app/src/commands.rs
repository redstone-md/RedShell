//! Every user-invocable command, declared once.
//!
//! The table drives the GPUI actions, default keybindings, the command
//! palette and `[keybindings]` overrides in `config.toml`. Adding a command
//! is one line here plus one arm in `Workspace::run_command`.

use std::collections::{BTreeMap, HashSet};

use gpui::{App, KeyBinding};

/// The platform whose key conventions the defaults follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    MacOs,
    Linux,
    Windows,
}

impl Platform {
    pub const CURRENT: Self = if cfg!(target_os = "macos") {
        Self::MacOs
    } else if cfg!(windows) {
        Self::Windows
    } else {
        Self::Linux
    };
}

/// Static command metadata.
#[derive(Debug, Clone, Copy)]
pub struct CommandDef {
    pub id: &'static str,
    pub category: &'static str,
    pub title: &'static str,
    /// Default keystrokes on macOS and on Linux/Windows, the one shown in
    /// the UI first. [`WINDOWS_KEYS`] replaces `other` where Windows differs.
    mac: &'static [&'static str],
    other: &'static [&'static str],
}

impl CommandDef {
    /// Default keystrokes on `platform`, the one shown in the UI first.
    pub fn default_keys(&self, platform: Platform) -> &'static [&'static str] {
        match platform {
            Platform::MacOs => self.mac,
            Platform::Linux => self.other,
            Platform::Windows => {
                WINDOWS_KEYS.iter().find(|(id, _)| *id == self.id).map_or(self.other, |(_, keys)| *keys)
            }
        }
    }
}

/// Windows defaults that differ from Linux, following Windows Terminal:
/// plain Ctrl+C copies a selection (and interrupts without one) and plain
/// Ctrl+V pastes. Linux leaves both to the shell. Paste Image takes the key
/// the AI agents paste images with on each platform.
const WINDOWS_KEYS: &[(&str, &[&str])] = &[
    ("terminal.copy_or_interrupt", &["ctrl-c"]),
    ("terminal.paste", &["ctrl-v", "ctrl-shift-v", "shift-insert"]),
    ("terminal.paste_image", &["alt-v"]),
];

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
    NewTab => "tab.new", "Tab", "New Tab", &["cmd-t"], &["ctrl-shift-t"];
    CloseTab => "tab.close", "Tab", "Close Tab", &["cmd-w"], &["ctrl-shift-w"];
    DuplicateTab => "tab.duplicate", "Tab", "Duplicate Tab", &[], &[];
    RenameTab => "tab.rename", "Tab", "Rename Tab…", &["cmd-shift-r"], &["ctrl-shift-r"];
    NextTab => "tab.next", "Tab", "Next Tab", &["cmd-shift-]"], &["ctrl-tab"];
    PrevTab => "tab.prev", "Tab", "Previous Tab", &["cmd-shift-["], &["ctrl-shift-tab"];
    MoveTabLeft => "tab.move_left", "Tab", "Move Tab Left", &[], &["ctrl-shift-pageup"];
    MoveTabRight => "tab.move_right", "Tab", "Move Tab Right", &[], &["ctrl-shift-pagedown"];
    ActivateTab1 => "tab.activate_1", "Tab", "Go to Tab 1", &["cmd-1"], &["ctrl-alt-1"];
    ActivateTab2 => "tab.activate_2", "Tab", "Go to Tab 2", &["cmd-2"], &["ctrl-alt-2"];
    ActivateTab3 => "tab.activate_3", "Tab", "Go to Tab 3", &["cmd-3"], &["ctrl-alt-3"];
    ActivateTab4 => "tab.activate_4", "Tab", "Go to Tab 4", &["cmd-4"], &["ctrl-alt-4"];
    ActivateTab5 => "tab.activate_5", "Tab", "Go to Tab 5", &["cmd-5"], &["ctrl-alt-5"];
    ActivateTab6 => "tab.activate_6", "Tab", "Go to Tab 6", &["cmd-6"], &["ctrl-alt-6"];
    ActivateTab7 => "tab.activate_7", "Tab", "Go to Tab 7", &["cmd-7"], &["ctrl-alt-7"];
    ActivateTab8 => "tab.activate_8", "Tab", "Go to Tab 8", &["cmd-8"], &["ctrl-alt-8"];
    ActivateTab9 => "tab.activate_9", "Tab", "Go to Last Tab", &["cmd-9"], &["ctrl-alt-9"];
    SplitRight => "pane.split_right", "Pane", "Split Right", &["cmd-d"], &["ctrl-shift-d"];
    SplitDown => "pane.split_down", "Pane", "Split Down", &["cmd-shift-d"], &["ctrl-shift-alt-d"];
    FocusNextPane => "pane.focus_next", "Pane", "Focus Next Pane", &["cmd-]"], &["ctrl-shift-]"];
    FocusPrevPane => "pane.focus_prev", "Pane", "Focus Previous Pane", &["cmd-["], &["ctrl-shift-["];
    ClosePane => "pane.close", "Pane", "Close Pane", &["cmd-alt-w"], &["ctrl-shift-alt-w"];
    CommandPalette => "palette.commands", "View", "Command Palette", &["cmd-shift-p"], &["ctrl-shift-p"];
    LaunchPalette => "palette.launch", "Launch", "Open Profile…", &["cmd-o"], &["ctrl-shift-o"];
    LaunchAgent => "agent.launch", "Launch", "Launch AI Agent…", &["cmd-shift-i"], &["ctrl-shift-i"];
    ConnectSsh => "ssh.connect", "Launch", "Connect to SSH Host…", &["cmd-shift-s"], &["ctrl-shift-s"];
    AddSshHost => "ssh.add_host", "Launch", "Add SSH Host…", &[], &[];
    EditSshHost => "ssh.edit_host", "Launch", "Edit SSH Host…", &[], &[];
    SshTunnels => "ssh.tunnels", "Launch", "SSH Tunnels…", &[], &[];
    BrowseSshFiles => "ssh.files", "Launch", "Browse SSH Host Files…", &[], &[];
    SelectTheme => "theme.select", "Appearance", "Select Theme…", &[], &[];
    ImportTheme => "theme.import_clipboard", "Appearance", "Import tweakcn Theme from Clipboard", &[], &[];
    InsertSnippet => "snippet.insert", "Terminal", "Insert Snippet…", &["cmd-shift-e"], &["ctrl-shift-e"];
    SearchSessions => "session.search", "History", "Search All Sessions…", &["cmd-shift-f"], &["ctrl-shift-alt-f"];
    BrowseHistory => "session.history", "History", "Browse Session History…", &["cmd-shift-h"], &["ctrl-shift-h"];
    ExportSession => "session.export", "History", "Export Session (asciicast)", &[], &[];
    RestartSession => "session.restart", "Terminal", "Restart Session", &[], &[];
    ClearScrollback => "terminal.clear", "Terminal", "Clear Scrollback", &["cmd-k"], &["ctrl-shift-k"];
    Copy => "terminal.copy", "Terminal", "Copy", &["cmd-c"], &["ctrl-shift-c", "ctrl-insert"];
    CopyOrInterrupt => "terminal.copy_or_interrupt", "Terminal", "Copy or Interrupt", &[], &[];
    Paste => "terminal.paste", "Terminal", "Paste", &["cmd-v"], &["ctrl-shift-v", "shift-insert"];
    // Declines (the key reaches the program) unless the pane is remote, the
    // clipboard holds just an image and no upload of the pane is running.
    PasteImage => "terminal.paste_image", "Terminal", "Paste Image", &["ctrl-v"], &["ctrl-v"];
    SelectAll => "terminal.select_all", "Terminal", "Select All", &["cmd-a"], &["ctrl-shift-a"];
    ScrollPageUp => "terminal.page_up", "Terminal", "Scroll Page Up", &["shift-pageup"], &["shift-pageup"];
    ScrollPageDown => "terminal.page_down", "Terminal", "Scroll Page Down", &["shift-pagedown"], &["shift-pagedown"];
    ScrollToTop => "terminal.scroll_top", "Terminal", "Scroll to Top", &["cmd-home"], &["ctrl-shift-home"];
    ScrollToBottom => "terminal.scroll_bottom", "Terminal", "Scroll to Bottom", &["cmd-end"], &["ctrl-shift-end"];
    Find => "terminal.find", "Terminal", "Find in Terminal…", &["cmd-f"], &["ctrl-shift-f"];
    FindNext => "terminal.find_next", "Terminal", "Find Next (Older)", &["cmd-g"], &["f3"];
    FindPrev => "terminal.find_prev", "Terminal", "Find Previous (Newer)", &["cmd-shift-g"], &["shift-f3"];
    PrevPrompt => "terminal.prev_prompt", "Terminal", "Jump to Previous Prompt", &["cmd-up"], &["ctrl-shift-z"];
    NextPrompt => "terminal.next_prompt", "Terminal", "Jump to Next Prompt", &["cmd-down"], &["ctrl-shift-x"];
    // Ctrl+Shift+= arrives as `+`; the numpad + and - keys arrive as `+` / `-`
    // on Windows and macOS and as `add` / `subtract` on Linux.
    ZoomIn => "view.zoom_in", "View", "Increase Font Size", &["cmd-=", "cmd-+"], &["ctrl-=", "ctrl-+", "ctrl-add"];
    ZoomOut => "view.zoom_out", "View", "Decrease Font Size", &["cmd--"], &["ctrl--", "ctrl-subtract"];
    ZoomReset => "view.zoom_reset", "View", "Reset Font Size", &["cmd-0"], &["ctrl-0"];
    ToggleSidebar => "view.toggle_sidebar", "View", "Toggle Sidebar", &["cmd-b"], &["ctrl-shift-b"];
    ToggleFullscreen => "view.toggle_fullscreen", "View", "Toggle Fullscreen", &["cmd-ctrl-f"], &["f11"];
    OpenSettings => "settings.open", "Settings", "Open Settings", &["cmd-,"], &["ctrl-,"];
    EditConfig => "settings.edit_file", "Settings", "Edit config.toml", &[], &[];
    ReloadConfig => "settings.reload", "Settings", "Reload Configuration", &[], &[];
    OpenConfigDir => "settings.reveal", "Settings", "Reveal Config Folder", &[], &[];
    ManageMux => "mux.manage", "Multiplexer", "Manage tmux / screen Sessions…", &["cmd-shift-m"], &["ctrl-shift-m"];
    AttachNative => "mux.attach_native", "Multiplexer", "Open tmux Session as Tabs…", &[], &[];
    ShowPlugins => "plugins.list", "Plugins", "Show Loaded Plugins", &[], &[];
    NewWindow => "app.new_window", "App", "New Window", &["cmd-n"], &["ctrl-shift-n"];
    CheckForUpdates => "app.check_updates", "App", "Check for Updates", &[], &[];
    Quit => "app.quit", "App", "Quit RedShell", &["cmd-q"], &["ctrl-shift-q"];
}

/// Default bindings merged with the user's `[keybindings]` table.
/// A user entry with an empty command removes the default for that key;
/// binding a command replaces all of its default keys, and every key the
/// user binds to it applies.
pub fn keymap(overrides: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    keymap_for(Platform::CURRENT, overrides)
}

fn keymap_for(platform: Platform, overrides: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut map: BTreeMap<String, String> = COMMANDS
        .iter()
        .flat_map(|c| c.default_keys(platform).iter().map(|k| ((*k).to_owned(), c.id.to_owned())))
        .collect();
    let rebound: HashSet<&str> = overrides.values().map(String::as_str).filter(|id| !id.is_empty()).collect();
    map.retain(|_, id| !rebound.contains(id.as_str()));
    for (key, id) in overrides {
        if id.is_empty() {
            map.remove(key);
        } else {
            map.insert(key.clone(), id.clone());
        }
    }
    map
}

/// The binding shown in the UI for a command: its first default key while
/// that is still bound, otherwise any key bound to it.
pub fn key_for(id: &str, keymap: &BTreeMap<String, String>) -> Option<String> {
    key_for_on(Platform::CURRENT, id, keymap)
}

fn key_for_on(platform: Platform, id: &str, keymap: &BTreeMap<String, String>) -> Option<String> {
    let bound = |key: &str| keymap.get(key).is_some_and(|v| v == id);
    COMMANDS
        .iter()
        .find(|c| c.id == id)
        .and_then(|c| c.default_keys(platform).iter().find(|k| bound(k)))
        .map(|k| (*k).to_owned())
        .or_else(|| keymap.iter().find(|(_, v)| v.as_str() == id).map(|(k, _)| k.clone()))
}

/// Key context in which a command's bindings fire. Apart from quitting and
/// fullscreen, none fire while a modal overlay is open (the workspace context
/// then also carries `Overlay`), and the clipboard keys leave text fields
/// such as the find bar to themselves.
fn binding_context(id: &str) -> &'static str {
    match id {
        "app.quit" | "view.toggle_fullscreen" => "Workspace",
        "terminal.copy"
        | "terminal.copy_or_interrupt"
        | "terminal.paste"
        | "terminal.paste_image"
        | "terminal.select_all" => "Workspace && !Overlay && !TextInput",
        _ => "Workspace && !Overlay",
    }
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
            gpui::KeyBindingContextPredicate::parse(binding_context(&id)).ok().map(Into::into),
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

#[cfg(test)]
mod tests {
    use super::*;

    const PLATFORMS: [Platform; 3] = [Platform::MacOs, Platform::Linux, Platform::Windows];

    #[test]
    fn default_keys_are_single_keystrokes_that_never_collide() {
        for platform in PLATFORMS {
            let mut seen = BTreeMap::new();
            for c in COMMANDS {
                for key in c.default_keys(platform) {
                    // A chord would hold its first key back from the shell
                    // until the chord times out.
                    assert!(gpui::Keystroke::parse(key).is_ok(), "{platform:?}: `{key}` is not one keystroke");
                    if let Some(other) = seen.insert(*key, c.id) {
                        panic!("{platform:?}: `{key}` is bound to both {other} and {}", c.id);
                    }
                }
            }
        }
    }

    #[test]
    fn bindings_stay_out_of_overlays_and_text_fields() {
        let fires = |id: &str, stack: &[&str]| {
            let stack: Vec<gpui::KeyContext> = stack.iter().map(|c| gpui::KeyContext::parse(c).unwrap()).collect();
            gpui::KeyBindingContextPredicate::parse(binding_context(id)).unwrap().depth_of(&stack).is_some()
        };
        let terminal = ["Workspace", "Terminal"];
        let find_bar = ["Workspace", "Terminal", "TextInput"];
        assert!(fires("tab.new", &terminal));
        assert!(fires("tab.new", &find_bar));
        assert!(!fires("tab.new", &["Workspace Overlay", "TextInput"]));
        assert!(!fires("tab.new", &["Workspace Overlay", "Terminal"]));
        assert!(fires("app.quit", &["Workspace Overlay", "TextInput"]));
        assert!(fires("terminal.paste", &terminal));
        assert!(!fires("terminal.paste", &find_bar));
    }

    #[test]
    fn windows_keys_name_real_commands() {
        for (id, _) in WINDOWS_KEYS {
            assert!(COMMANDS.iter().any(|c| c.id == *id), "unknown command {id}");
        }
    }

    #[test]
    fn alt_digits_stay_with_the_shell() {
        for platform in [Platform::Linux, Platform::Windows] {
            let map = keymap_for(platform, &BTreeMap::new());
            assert!((1..=9).all(|n| !map.contains_key(&format!("alt-{n}"))));
            assert_eq!(map.get("ctrl-alt-1").map(String::as_str), Some("tab.activate_1"));
        }
    }

    #[test]
    fn plain_ctrl_c_and_v_copy_and_paste_only_on_windows() {
        let windows = keymap_for(Platform::Windows, &BTreeMap::new());
        let linux = keymap_for(Platform::Linux, &BTreeMap::new());
        assert_eq!(windows.get("ctrl-c").map(String::as_str), Some("terminal.copy_or_interrupt"));
        assert_eq!(windows.get("ctrl-v").map(String::as_str), Some("terminal.paste"));
        assert!(!linux.contains_key("ctrl-c"));
        // Paste Image hands Ctrl+V on to the shell unless it uploads an image.
        assert_eq!(linux.get("ctrl-v").map(String::as_str), Some("terminal.paste_image"));
        assert_eq!(windows.get("alt-v").map(String::as_str), Some("terminal.paste_image"));
        for map in [&windows, &linux] {
            assert_eq!(map.get("ctrl-insert").map(String::as_str), Some("terminal.copy"));
            assert_eq!(map.get("shift-insert").map(String::as_str), Some("terminal.paste"));
        }
        assert_eq!(key_for_on(Platform::Windows, "terminal.paste", &windows).as_deref(), Some("ctrl-v"));
        assert_eq!(key_for_on(Platform::Linux, "terminal.copy", &linux).as_deref(), Some("ctrl-shift-c"));
    }

    #[test]
    fn overrides_replace_and_remove_defaults() {
        let overrides =
            BTreeMap::from([("ctrl-t".to_owned(), "tab.new".to_owned()), ("ctrl-shift-w".to_owned(), String::new())]);
        let map = keymap_for(Platform::Linux, &overrides);
        assert_eq!(map.get("ctrl-t").map(String::as_str), Some("tab.new"));
        assert!(!map.contains_key("ctrl-shift-t"));
        assert!(!map.contains_key("ctrl-shift-w"));
        assert_eq!(key_for_on(Platform::Linux, "tab.new", &map).as_deref(), Some("ctrl-t"));
    }

    #[test]
    fn several_user_keys_for_one_command_all_apply() {
        let overrides = BTreeMap::from([
            ("alt-t".to_owned(), "tab.new".to_owned()),
            ("ctrl-t".to_owned(), "tab.new".to_owned()),
            ("f2".to_owned(), "tab.new".to_owned()),
        ]);
        let map = keymap_for(Platform::Linux, &overrides);
        let keys: Vec<&str> = map.iter().filter(|(_, id)| *id == "tab.new").map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["alt-t", "ctrl-t", "f2"]);
    }
}
