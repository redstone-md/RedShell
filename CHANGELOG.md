# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- When RedShell crashes, the reason is written to `data/crash.log` (`%APPDATA%\redshell\crash.log`
  on Windows), where until now the window just closed without a trace.

## [0.0.3] - 2026-12-04

This release adds `redshell-server`, which keeps shells and coding agents running on an
always-on machine such as a Raspberry Pi, for the desktop and for RedShell Remote, the web app it
serves to phones. SSH hosts also get a home in the app: an editor instead of `config.toml`,
password dialogs backed by the system keychain, port forwards and a file browser.

**Upgrading from 0.0.2.** `ssh.askpass` is on by default: with OpenSSH 8.4 or newer, ssh's
password, passphrase and host key prompts now appear in a RedShell dialog instead of the
terminal, and older clients, such as the OpenSSH 8.1 that ships with Windows 10, keep prompting
in the terminal. Set `ssh.askpass = false` to keep the terminal prompts everywhere. A host in
`[[ssh.hosts]]` whose `name` is also a `Host` alias in `~/.ssh/config` now connects through the
alias (while `ssh.import_ssh_config` is on), so the alias's `IdentityFile`, `ProxyJump` and other
options apply under the fields set in RedShell; rename the entry if it was meant to bypass the
alias. Entries RedShell adds to `config.toml` now list their keys in the order of the settings,
starting with an SSH host's `name`, and leave empty host fields out; existing entries are not
touched, so this is cosmetic.

### Added
- SSH hosts are added and edited in a dialog: *Add SSH Host…* (also the "+" next to the
  sidebar's SSH hosts), *Edit SSH Host…*, a right-click menu on each host in the sidebar to
  connect, edit, duplicate or delete it, and Alt+E in the *Connect to SSH Host* picker.
- Hosts can be put in groups, which the sidebar and the host picker show. Editing a host from
  `~/.ssh/config` keeps the changes in RedShell and leaves the file alone; *Reset to
  ~/.ssh/config* drops them.
- RedShell asks for SSH passwords, passphrases and new host keys in its own dialog and can keep
  passwords and passphrases in the system keychain (`ssh.askpass`, OpenSSH 8.4 or newer), also
  for native tmux attach. The host editor shows, changes or removes a host's saved password.
- *Install Key on Server…* adds your public key to a host's `authorized_keys`, as `ssh-copy-id`
  does, and creates an ed25519 key first if you have none.
- Port forwards (local, remote and SOCKS) on SSH hosts, run as background tunnels: start and stop
  them from a host's *Port Forwarding* menu or *SSH Tunnels…*, open them with RedShell
  (`auto_start`), and see in the sidebar which hosts have one up.
- The host editor sets agent forwarding (`forward_agent`) and a startup command that runs after
  login, before the shell or the `attach_session` session.
- *Browse Files…* shows an SSH host's files over SFTP (from a host's or an SSH tab's menu, Alt+F
  in the host picker, or *Browse SSH Host Files…*): download, upload by picking or dropping,
  create, rename, delete, and open a terminal in the folder. Transfers outlive the dialog.
- `redshell-server` keeps shells, coding agents and SSH sessions running on an always-on machine,
  set up in a `[server]` section of its `config.toml` ([docs/REMOTE.md](docs/REMOTE.md)). Releases
  carry it for Linux (`.deb` with a per-user systemd unit, and `.tar.gz`) and for macOS.
- Behind Tailscale Serve or cloudflared on the same machine, the server trusts the proxy's
  `X-Forwarded-For` without any `trusted_proxies`, so each client meets its own sign-in backoff.
- The server signs in with a password, with backoff, or a passkey (Face ID, Touch ID, Windows
  Hello, a security key). Browsers and devices are listed with when they were last seen and can be
  revoked, an account can turn password sign-in off, and `redshell-server user` manages accounts.
- Claude Code permission requests can be answered from any connected client or in Claude Code's
  own dialog, whichever comes first, and Claude Code and Codex report when they work, wait for
  input or finish. A Codex `notify` program of your own still runs.
- Web Push notifications when an agent asks for approval, waits for input or finishes, and when
  a program fails or raises a notification, chosen per browser and held back while you are
  typing into that session.
- RedShell Remote, the web app the server serves, for phones and browsers: an inbox of sessions
  that need you, terminals with a key bar and a composer, approval sheets with diffs, new sessions
  in any folder, passkeys, notifications and the server's SSH hosts, in two columns on wide screens.
- The desktop connects to RedShell servers: add them under *Settings → Servers* (`[remote]` in
  `config.toml`) and sign in with a password or a short code you approve in a signed-in browser,
  which says whether the request came from your own address. The token stays in the keychain.
- A *Servers* section in the sidebar lists a server's sessions with what their agents are doing.
  They open as tabs that only detach when closed and come back on the next start, with an agent's
  pending approval above the terminal.
- *Send to Server* in an SSH host's menu copies the host to a server, without its identity file,
  through the server's hosts API, which edits its `config.toml` in place and keeps the comments.
- `redshell-protocol`, the wire types shared by the server, the desktop and (as TypeScript)
  RedShell Remote.

### Changed
- `ssh.askpass` is on by default, so ssh's prompts appear in RedShell's dialog where OpenSSH 8.4 or
  newer is installed.
- A saved host named after a `~/.ssh/config` alias connects through the alias, with the fields
  set in RedShell passed on top (`-p`, `-l`, `HostName`).
- New entries in `config.toml` list their keys in the order of the settings, and SSH hosts leave
  empty fields out.
- Shift+Tab moves back through dialogs and lists, as Tab moves on.

### Fixed
- Native tmux tabs get the right size on tmux 3.2, which ignores per-window sizes.
- Hosts listed from `ssh.ssh_config_path` connect: ssh now reads that file too (`-F`).

### Security
- `redshell-server` accepts browser requests only from its own origin (exactly `public_url` when
  that is https), needs `X-RedShell: 1` on every request that changes something (protocol
  version 2), and sends HSTS whenever clients reach it over https.
- Adding or removing a passkey, turning passkey-only on or off, approving a pairing and signing
  out another browser or device need a re-authentication within the last five minutes.
- Turning passkey-only on ends the password's sign-ins, a password change drops pairing approvals
  still waiting, and `user passwd` lists the passkeys that still sign in and takes
  `--revoke-passkeys`.
- Strangers cannot fill the server's memory, log or connections: passkey sign-ins are stateless,
  limits count IPv6 by /64, bodies, names, pairing requests and connections are bounded, and slow
  clients time out. The sign-in backoff stops at 15 minutes per address and 2 per name.
- Push messages go only to public https endpoints on port 443, and *Browse Files…* skips
  downloaded names that could leave the target folder.
- RedShell Remote asks "Confirm it's you" (a passkey or the password) before a change that needs
  a re-authentication and then makes the change, and its pairing page warns that approving signs
  the device in as you, with the address the request came from and a warning when that is
  another network.

## [0.0.2] - 2026-12-01

This release gives RedShell its own title bar, makes it feel at home on Windows, and fixes the
rough edges of the first preview: selections in full-screen agents, tmux sessions after a
restart, and a settings panel that rewrote your `config.toml`.

**Upgrading from 0.0.1.** The configuration file that 0.0.1 created sets `confirm_close_tab`,
`confirm_close_window` and `confirm_quit` to `"always"` and `retain_days` to `0`, and those
lines keep the old behaviour. To get the new defaults, which ask only when work would be lost
and keep recordings for 30 days, delete those four lines from the `[safety]` and `[history]`
sections, or set them yourself: `confirm_close_tab = "running"`,
`confirm_close_window = "multiple_tabs"`, `confirm_quit = "multiple_tabs"` and
`retain_days = 30`. Panes now close when their program ends successfully
(`terminal.close_on_exit = "graceful"`); set it to `"never"` to keep them open. If you saved settings from the 0.0.1 settings panel, your file also contains every
other option; apart from these four, those values match the new defaults and can stay.

### Added
- Installers for Windows (setup), Linux (.deb, AppImage) and macOS (.dmg).
- An app icon, which the Windows executable carries together with its version information, and
  a desktop entry with icons for Linux.
- RedShell looks for a newer release on GitHub shortly after it starts and then once a day, and
  offers it in a notification that you can follow or skip for that version. *Check for Updates*
  in the command palette checks right away. Nothing is downloaded or installed for you, and
  `updates.check = false` (or the switch on the Safety page) turns the check off.
- Tabs have a right-click menu to rename, duplicate or split them, and to close one tab, the
  other tabs or the tabs to the right; closing several tabs asks once.
- The window opens again where you closed it, with its size and maximised or full-screen state,
  and a new window opens slightly offset from the one it came from.
- *Paste Image* hands a screenshot to an AI agent running on an SSH host, also inside tmux or
  screen there: when the clipboard holds an image, `Ctrl+V` (`Alt+V` on Windows) uploads it to
  the host and types its path into the prompt. On Windows this includes bitmap-only screenshots
  such as the one PrintScreen copies.
- Shell integration loads by itself in bash, zsh, fish and PowerShell without any change to
  your profile, so the working directory and prompt jumping work in a fresh install.
- Settings lets you pick the shell from those found on your computer, follow the system's light
  or dark mode with a theme for each, and set the font weight, the letter spacing and how much
  inactive panes dim.
- Text fields behave like native ones: you can select with the mouse, a double-click or
  Shift with the arrows, delete whole words, and cut, copy and paste the selection, also with
  `Ctrl+Insert` and `Shift+Insert` and, on Windows and Linux, the terminal's `Ctrl+Shift+C` and
  `Ctrl+Shift+V`.
- New keys: `Ctrl+Shift+F` finds in the terminal and `F3` / `Shift+F3` step through the matches,
  `Ctrl+Alt+1`…`9` switch tabs on Windows and Linux, `Shift` with the wheel scrolls RedShell's
  own scrollback even while a program uses the mouse, and `Ctrl` with the wheel, `Ctrl++` or the
  numpad keys zoom.
- `terminal.close_on_exit` decides whether a pane closes when its program ends.

### Changed
- On Windows the system title bar is gone: the tabs, a sidebar toggle and the window controls,
  with snap layouts, share one strip at the top. On macOS the same strip sits beside the traffic
  lights, and on Linux below the window manager's title bar. Tabs share its width like browser
  tabs, shrinking as you open more, and show short paths with `~` for your home folder.
- The sidebar shows your open sessions and SSH hosts by default. Shells, agents, tmux and screen
  sessions and recent history can be turned on in Settings → Appearance, you can resize the
  sidebar by dragging its edge or hide it with the toggle in the title bar, and the permanent
  recording badge is gone.
- RedShell asks before closing only when work would be lost: closing a tab asks while a program
  runs in it, and closing a window or quitting asks when more than one tab is open or a program
  runs. A pane whose program exits successfully closes, one that fails stays open with its
  error, and closing the last tab closes the window.
- Recordings are kept for 30 days by default instead of forever; pinned sessions are still kept
  until you delete them.
- The settings panel edits `config.toml` in place and changes only the keys you changed, so your
  comments, order and formatting stay. A file with an error is never overwritten: until it is
  fixed, changes apply without being saved and a notification offers to open the file.
- Zoom applies to the current window and is no longer saved, and `Ctrl+0` returns to your
  configured font size.
- On Windows, `Ctrl+C` copies the selection or interrupts the program when nothing is selected,
  and `Ctrl+V` pastes, as in Windows Terminal. `Ctrl+Insert` and `Shift+Insert` copy and paste
  on Windows and Linux.
- `Ctrl+K` reaches the shell immediately, because the theme picker no longer has a key chord;
  it stays in the command palette and Settings. Searching all sessions moved to
  `Ctrl+Shift+Alt+F`.
- The mouse wheel scrolls three lines per notch on Windows and Linux instead of nine.
- The status bar is quieter: the theme name and shortcut hints are gone, and the grid size only
  appears while a pane is being resized.
- *Edit config.toml* opens the file in the system editor unless `$VISUAL` or `$EDITOR` names a
  terminal editor.
- On Windows, RedShell no longer polls tmux through WSL in the background, which kept the WSL
  virtual machine running; WSL sessions are listed when you open the session manager or show
  them in the sidebar.
- The session manager lists an SSH host's sessions and windows over a single connection instead
  of one per session, which on Windows took a full SSH handshake each. It shows the sessions it
  found last time right away while it checks again, and keeps them on screen with the error when
  the host can't be reached. Its name field has the keyboard when it opens.
- The sidebar's tmux section also lists the sessions on SSH hosts you have a tab open on, and on
  hosts set up with `attach_session`, each under its host's name. Hosts with an open tab are
  checked about once a minute without ever prompting for a password; one that can't be reached
  says why in one line and is tried again after five minutes.
- The sidebar's edge can be grabbed on the border line itself and just beside it.
- The settings panel and dialogs fit into small windows and scroll, the Keybindings page reads
  as plain command names and keys, and messages throughout the app are written in plain words.

### Fixed
- Selecting text in full-screen programs such as Claude Code and Codex works: the selection no
  longer disappears when they repaint, and mouse drags and motion are reported to programs that
  ask for them.
- Closing a tab or quitting no longer types Enter and Ctrl+D into the program, which could log
  out the shell inside tmux and end the session.
- tmux sessions attached natively come back after a restart. A tab attached to a session that
  has since ended shows tmux's error instead of creating a new session, re-attaching `work` no
  longer picks `work2`, and a failed attach says why.
- Tabs come back after a restart with their split panes, the name you gave them and the same
  tab and pane active, instead of every pane opening as a tab of its own. A tab's name belongs
  to the tab, so it stays when you split it or click another of its panes.
- The background image shows behind the text again, transparent and blurred windows no longer
  stack their backgrounds, the sidebar and title bar follow the window's transparency, and
  changing `window_background` applies without a restart.
- `letter_spacing` had no effect.
- On Windows, the working directory is tracked (OSC 7, Git Bash paths and OSC 9;9 from
  PowerShell, oh-my-posh and Starship), so new tabs and splits open in the right folder, and
  RedShell can tell an idle shell from a running program when deciding whether to ask before
  closing.
- With a Russian layout, `Ctrl` with keys such as `Х` and `Ъ` sends the same control codes as
  their Latin counterparts.
- App shortcuts no longer fire behind an open dialog, so keys reach the dialog's input; quitting
  and full screen still work there.
- Pasting with the right or middle mouse button asks before pasting several lines, like the
  paste key does.
- Shell integration reports the exit status in zsh, handles folders containing `%`, keeps your
  own bash `DEBUG` trap, and no longer wraps the PowerShell prompt twice.
- Long titles and paths end with an ellipsis instead of spilling out, and tooltips with long
  paths no longer overlap their second line.
- Typing into the find bar reaches it again.
- Attaching to, killing or renaming tmux sessions over SSH works when the remote login shell is
  zsh, and restored WSL tmux tabs reopen in the distribution they ran in.
- A program ended by a signal reports 128 plus the signal's number, as a shell does: 130 after
  Ctrl+C, so a pane set to close on a clean exit closes after it, and 139 after a crash.
- Saving a setting keeps config.toml's file permissions, keeps comments with their SSH host when
  a host is removed, and keeps sidebar sections added by a newer version.
- zsh shell integration loads when the data folder contains spaces, as it does on macOS, and on
  Windows the working directory reported by Cygwin, or by Git Bash on a computer with a DNS host
  name, is followed too.
- Closing a WSL tab on Windows, whether opened with `wsl.exe` or the `bash.exe` that starts WSL,
  asks first, because the programs running inside it can't be seen from Windows.
- The config editor tab asks before closing and is not reopened after a restart, splitting or
  duplicating it opens a shell instead of a second editor, and an `$EDITOR` with quotes or
  spaces in its path works.
- A confirmed multi-line paste goes to the pane it came from, even after switching tabs.
- The plugins dialog takes the keyboard and closes with Esc.
- Paste Image no longer holds back Ctrl+V while an upload runs, and an upload gives up once it
  stops making progress, so a large screenshot gets through a slow link.
- Duplicating a tmux tab opened as tabs opens a new window in that session.
- Clicking the tab bar while a dialog is open only switches tabs, so a half-finished dialog is
  never lost.
- Several keys bound to the same command in `[keybindings]` all work.
- Closing the last window notifies plugins and saves history the same way quitting does.
- A host where tmux has never run lists no sessions instead of an "error connecting" message, and
  listing or killing sessions over SSH gives up after 30 seconds when the host stops answering.

### Security
- On Windows, a working directory reported by a program is only used when it is a local drive
  path or a share of a local WSL distribution. Other network paths are ignored, because merely
  checking one makes Windows authenticate to that host.

## [0.0.1] - 2026-11-30

First public preview.

### Added
- GPU-rendered terminal on GPUI with alacritty's VT parser: tabs, draggable split panes,
  mouse reporting, bracketed paste, OSC 52 clipboard, in-pane find, Ctrl/⌘+click links
  (including OSC 8), IME input and prompt jumping with shell integration (OSC 7/133).
- Session history: every byte recorded to SQLite with FTS5 search across all sessions,
  read-only replay, restore as a live tab, pin/delete, asciicast export; open tabs and their
  scrollback come back after a restart or crash.
- Close protection: confirmation for tabs, panes, windows and quitting, where Enter and Esc
  cancel; optional typed confirmation word.
- SSH hosts from `~/.ssh/config` and `config.toml` through the system OpenSSH client.
- tmux and GNU screen management locally, over SSH and through WSL, plus native tmux
  control-mode attach (tmux windows as tabs, panes as splits).
- AI coding agent launcher (Claude Code, Codex CLI, Gemini CLI, Copilot CLI, opencode, Aider,
  Cursor Agent, Qwen Code, Goose, Crush, custom agents).
- Plugins: Rust trait, declarative `plugin.toml` and JSON-lines hook processes.
- shadcn/tweakcn themes with live preview, CSS import from file or clipboard, 11 built-in
  themes; settings UI for fonts, opacity, background image, cursor, safety, history and
  keybindings; hot-reloaded `config.toml`.

[0.0.3]: https://github.com/redstone-md/RedShell/compare/v0.0.2...v0.0.3
[0.0.2]: https://github.com/redstone-md/RedShell/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/redstone-md/RedShell/releases/tag/v0.0.1
