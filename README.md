# RedShell

A fast, modular terminal workspace written in Rust on [GPUI](https://www.gpui.rs/), the
GPU-accelerated UI framework behind Zed.

RedShell is a terminal emulator plus a session manager. It records every session so you can
search and restore it later, opens SSH hosts and AI coding agents as tabs, manages tmux and
screen sessions natively, and makes it hard to close something by accident.

![RedShell main window: sidebar with sessions, shells, agents, SSH hosts and tmux, and a tab running git log and tests](docs/screenshots/main.png)

> **RU, коротко.** RedShell — лёгкий кроссплатформенный терминал на Rust + GPUI. Он побайтово
> записывает каждую сессию в SQLite с полнотекстовым поиском и восстанавливает вкладки со
> скроллбэком после перезапуска. Внутри — SSH-клиент (через системный OpenSSH и
> `~/.ssh/config`), запуск AI-агентов (Claude Code, Codex, Gemini CLI, Aider и др.) и
> нативное управление tmux/screen: локально, по SSH и через WSL на Windows. Есть плагины
> (Rust, `plugin.toml` или хук-процесс на любом языке), темы shadcn/tweakcn (CSS вставляется
> как есть) и защита от случайного закрытия: Enter и Esc в диалоге *отменяют*, подтверждение —
> только кликом или Ctrl+Enter.

---

## Highlights

| | |
|---|---|
| **Fast, light** | GPU rendering through GPUI and alacritty's VT parser. PTY output coalesces into one repaint per frame. The release build uses LTO and is stripped. |
| **History** | Every byte of output is stored with a timestamp in SQLite. Output, commands and titles are indexed with FTS5. You can view any past session read-only, restore it as a live tab with its scrollback, or export it as an [asciicast](https://docs.asciinema.org/manual/asciicast/v2/) file. Recordings are kept for 30 days by default; pinned sessions are kept until you delete them. |
| **Restore** | Open tabs survive restarts, crashes and `kill -9`: they come back in the same directory with their scrollback replayed. Tabs attached to a tmux or screen session, natively or not, re-attach to it live. With `multiplexer.auto_attach_local`, every tab runs inside tmux. |
| **Hard to close** | Closing a tab asks first while a program is running in it, and closing a window or quitting asks when more than one tab is open (all configurable). **Enter and Esc cancel.** You confirm only by clicking or pressing Ctrl/⌘+Enter, and you can also require typing a word. A pane closes when its program exits cleanly and stays open to show the error when it fails; closing the last tab closes the window, as in other terminals. |
| **SSH** | Hosts come from `~/.ssh/config` and `[[ssh.hosts]]`. RedShell drives the system OpenSSH, so agent forwarding, FIDO keys, ProxyJump and ControlMaster all work. A host can auto-attach to a remote tmux or screen session. |
| **tmux / screen** | A native manager lists, attaches, creates and kills sessions and shows tmux windows. It works locally, on any SSH host, and on Windows through a native tmux build or WSL. |
| **Native tmux** | *Attach tmux Session Natively…* (or *Open as tabs* in the manager) drives tmux through control mode (`tmux -C`), like iTerm2: every tmux window becomes a RedShell tab and every pane a native pane with its own scrollback, search and history recording. Splits follow tmux's layout, and splitting a native pane splits it in tmux. Closing a tab asks whether to detach (the default, the window keeps running) or kill the tmux window; quitting RedShell or losing the connection only detaches. Needs tmux 3.2 or newer; over SSH it needs key or agent authentication. |
| **AI agents** | Claude Code, Codex CLI, Gemini CLI, Copilot CLI, opencode, Aider, Cursor Agent, Qwen Code, Goose and Crush are detected on `PATH` and start in the current tab's folder. Add your own with `[[agents.custom]]`. |
| **Plugins** | Rust `Plugin` trait, declarative `plugin.toml` (commands, profiles, themes, snippets), and hook processes in any language that speak JSON lines. |
| **Themes** | The UI uses shadcn/ui tokens, so any [tweakcn](https://tweakcn.com) CSS export works as-is: drop the file into `themes/` or use *Import tweakcn Theme from Clipboard*. The theme picker previews live. Built in: RedShell (light and dark), Neutral, Nebula, Catppuccin Mocha, Tokyo Night, Nord, Gruvbox, Rosé Pine, Solarized Light. |
| **Customisable** | Fonts, line height, padding, cursor, opacity, transparent or blurred window, background image, tab bar position, sidebar, status bar and every keybinding. `config.toml` hot-reloads. |
| **Cross-platform** | Linux (X11 and Wayland), macOS, Windows (ConPTY). |

## Screenshots

| | |
|---|---|
| ![Split panes](docs/screenshots/splits.png) | ![Command palette](docs/screenshots/palette.png) |
| **Split panes** | **Command palette** |
| ![Theme grid in Settings](docs/screenshots/themes.png) | ![Full-text search across all recorded sessions](docs/screenshots/search.png) |
| **Themes** | **Search across sessions** |
| ![tmux session manager](docs/screenshots/mux.png) | ![In-pane find with highlighted matches](docs/screenshots/find.png) |
| **tmux / screen manager** | **Find in terminal** |
| ![RedShell Light theme with split panes](docs/screenshots/light.png) | |
| **Light theme** | |

Screenshots are taken headlessly with [`scripts/screenshot.sh`](scripts/screenshot.sh).

## Install

Every [release](https://github.com/redstone-md/RedShell/releases) has an installer and a
portable archive for each platform, each with a `.sha256` checksum next to it. To update, install
the newer release the same way; your settings and history are kept.

**Windows.** Run `redshell-<version>-windows-x86_64-setup.exe`. It installs for your user only,
without an administrator prompt, adds RedShell to the Start menu and the desktop (untick the
desktop shortcut on the last page if you don't want it), and registers an uninstaller under
Apps & Features. Uninstalling leaves your settings and history in `%APPDATA%\redshell`.
Builds are not code-signed yet, so SmartScreen warns on the first run: choose *More info*, then
*Run anyway*. The portable `windows-x86_64.zip` holds `redshell.exe`, which runs from any folder.

**Linux.** On Debian, Ubuntu and their derivatives, install the `.deb`, which pulls in the
libraries RedShell needs (Vulkan loader and driver, xkbcommon, Wayland, X11):

```sh
sudo apt install ./redshell-<version>-linux-x86_64.deb
```

On other distributions, use the AppImage: make it executable with
`chmod +x redshell-<version>-linux-x86_64.AppImage` and run it. The `.tar.gz` holds the bare
binary plus a desktop entry and icons; to get the launcher entry, copy the binary onto your
`PATH` and the bundled `share` folder into `~/.local`:

```sh
install -Dm755 redshell ~/.local/bin/redshell
cp -r share ~/.local/
```

**macOS.** Open `redshell-<version>-macos-universal.dmg` and drag RedShell into Applications.
The app runs natively on Apple silicon and Intel Macs with macOS 10.15.7 or newer. It is not
notarized yet, so the first time, right-click RedShell in Applications, choose *Open*, then
*Open* again in the dialog; after that it starts normally. On recent macOS versions where that
dialog only offers *Done*, allow it under *System Settings → Privacy & Security → Open Anyway*.

RedShell checks GitHub for a newer release once a day and tells you when there is one; you
download and install it yourself. Turn this off with `updates.check = false` (see
[docs/CONFIG.md](docs/CONFIG.md#updates)).

## Build

```sh
# Linux: GPUI needs these system libraries
sudo apt install libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev \
                 libx11-xcb-dev libxcb-xkb-dev libfontconfig-dev libfreetype-dev libzstd-dev

cargo run --release            # binary: target/release/redshell
cargo test --workspace         # unit and integration tests (PTY, SQLite, tmux, plugins)
```

macOS needs Xcode command-line tools. Windows needs the MSVC toolchain.

`REDSHELL_HOME=/some/dir` keeps config and data in one folder, which is useful for portable
installs and testing.

## Default keys

Linux and Windows use Ctrl+Shift so that plain Ctrl stays with the shell. On macOS, read
`ctrl-shift` as `⌘`. Windows also follows Windows Terminal for the clipboard: `Ctrl+C` copies
the selection, or interrupts the program when nothing is selected, and `Ctrl+V` pastes.

| Action | Key |
|---|---|
| Command palette | `Ctrl+Shift+P` |
| Open profile (shell, agent, SSH, plugin) | `Ctrl+Shift+O` |
| Launch AI agent / connect SSH | `Ctrl+Shift+I` / `Ctrl+Shift+S` |
| Search all sessions | `Ctrl+Shift+Alt+F` (macOS `⌘⇧F`) |
| Session history | `Ctrl+Shift+H` |
| In history / search: pin, open in new window, delete | `Alt+P` / `Alt+Enter` / `Shift+Delete` |
| tmux / screen manager | `Ctrl+Shift+M` |
| Attach tmux natively | palette: *Attach tmux Session Natively…* (`mux.attach_native`) |
| New / close tab | `Ctrl+Shift+T` / `Ctrl+Shift+W` |
| Split right / down | `Ctrl+Shift+D` / `Ctrl+Shift+Alt+D` |
| Next / previous pane | `Ctrl+Shift+]` / `Ctrl+Shift+[` |
| Go to tab N | `Ctrl+Alt+1…9` (macOS `⌘1…9`); 9 is the last tab |
| Copy / paste | `Ctrl+Shift+C` / `Ctrl+Shift+V`, or `Ctrl+Insert` / `Shift+Insert` (Windows also `Ctrl+C` / `Ctrl+V`) |
| Paste image into an agent on an SSH host | `Ctrl+V` (Windows `Alt+V`), see [below](#pasting-images-into-remote-agents) |
| Find in terminal | `Ctrl+Shift+F` (macOS `⌘F`); `Enter` / `Shift+Enter` or `F3` / `Shift+F3` (macOS `⌘G` / `⌘⇧G`) older / newer match while the bar is open, `Alt+C` case, `Alt+R` regex, `Esc` close |
| Open link (URL or OSC 8 hyperlink) | `Ctrl`+click, underlined while `Ctrl` is held (macOS `⌘`) |
| Previous / next prompt | `Ctrl+Shift+Z` / `Ctrl+Shift+X` (macOS `⌘↑` / `⌘↓`) |
| Zoom | `Ctrl+=` (also `Ctrl++` and numpad `+`) / `Ctrl+-` / `Ctrl+0`, or `Ctrl`+wheel |
| Settings | `Ctrl+,` |
| Theme picker | palette: *Select Theme…* (`theme.select`), or Settings → Appearance |
| Quit | `Ctrl+Shift+Q` |

You can rebind any key in `[keybindings]`. The palette lists every command id.

With the mouse, drag the line between split panes to resize them; double-click it to make the
panes equal again. Drag tabs to reorder them, hover a tab for its full title and folder, and
middle-click a tab to close it (with the usual confirmation). Right-click a tab to rename,
duplicate or split it, or to close it, the other tabs or the tabs to its right; closing several
tabs asks once.

RedShell opens where you left it: the size, position and maximised or full-screen state of the
last window you closed are kept in `data/window.json`, and a new window opens slightly offset
from the one you opened it from.

In the terminal, drag to select text (double-click selects a word, triple-click a line), right-click
to copy the selection or paste when there is none, and middle-click to paste. The selection stays
put while programs redraw and clears when you click or type. Programs that use the mouse
themselves, such as Claude Code, vim or htop, receive left clicks, drags and the wheel instead; hold
`Shift` (on macOS also `Option`) to select text in them as usual, and `Shift` with the wheel to
scroll RedShell's own scrollback. `Ctrl` with the wheel changes the font size.

## Pasting images into remote agents

AI agents such as Claude Code, Codex and Gemini CLI read a pasted screenshot straight from the
clipboard, which an agent running on an SSH host cannot see. In those panes RedShell's
*Paste Image* key (`Ctrl+V`, or `Alt+V` on Windows, the keys Claude Code uses) acts while the
clipboard holds an image and no text: it uploads the image to `~/.cache/redshell/paste` on the
host and types the file's path into the prompt, which the agents attach like a pasted image.
This works for SSH tabs and for tmux or screen sessions on an SSH host, attached normally or
natively. On Windows it also picks up bitmap-only screenshots, such as the one PrintScreen
copies. Everywhere else, WSL included (Claude Code reads the Windows clipboard from there), and
whenever the clipboard holds text, the key goes to the program as usual.

The upload is a separate `ssh` connection with the tab's host and options in batch mode, so it
needs key or agent authentication (a password prompt cannot be answered) and reuses a
`ControlMaster` connection when your `~/.ssh/config` sets one up. Uploaded files are readable
only by you and are deleted after a week, at the next upload. Turn this off with
`terminal.paste_image_upload = false`.

## Shell integration

New tabs running bash, zsh, fish or PowerShell load RedShell's integration script from
[`shell-integration/`](shell-integration) automatically, after your own startup files, so there is
no profile to edit. It reports the working directory (OSC 7, or OSC 9;9 from PowerShell) and exact
command boundaries (OSC 133). Prompt marks also enable *Jump to Previous/Next Prompt*. Prompts
that already report the directory with OSC 9;9, such as oh-my-posh and Starship on Windows, are
understood as well. Without integration, RedShell falls back to reading the prompt line when you
press Enter.

Turn it off with `terminal.shell_integration = false`; the
[configuration reference](docs/CONFIG.md#shell-integration) explains how each shell is started.
When a shell starts with arguments of your own (say `bash --norc`), source the script yourself:

```sh
# ~/.bashrc
[ -n "$REDSHELL_SESSION" ] && source ~/RedShell/shell-integration/redshell.bash
```

## Documentation

* [Configuration reference](docs/CONFIG.md)
* [Writing plugins](docs/PLUGINS.md), with a full example in [`examples/plugins/hello`](examples/plugins/hello)
* [Architecture](docs/ARCHITECTURE.md)

## Workspace layout

```
crates/
  redshell-core      settings, Launchable/LaunchProfile, commands, events, fuzzy matcher
  redshell-theme     shadcn token model, tweakcn CSS importer (oklch/hsl/hex), registry
  redshell-terminal  PTY + VT engine, input/mouse encoding, render snapshots, OSC 7/133
  redshell-history   SQLite + FTS5 recorder, search, restore, asciicast export
  redshell-remote    SSH profiles, ~/.ssh/config, tmux/screen over local/SSH/WSL
  redshell-agents    AI agent detection and launch profiles
  redshell-plugin    Plugin trait, plugin.toml manifests, JSON-lines hook processes
  redshell-ui        shadcn-style GPUI components (Button, Input, Modal, Toast, …) and Lucide icons
  redshell-app       the application (workspace, terminal view, palette, settings)
```

## License

MIT
