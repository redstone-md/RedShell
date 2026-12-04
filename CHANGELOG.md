# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added
- SSH hosts are added and edited in a dialog instead of `config.toml`: *Add SSH Host…* (also the
  "+" next to the sidebar's SSH hosts) and *Edit SSH Host…* in the command palette, a right-click
  menu on each host in the sidebar to connect, edit, duplicate or delete it, and an edit button
  (Alt+E) in the *Connect to SSH Host* picker.
- Hosts can be put in groups, which the sidebar lists them under and the host picker shows.
- Editing a host from `~/.ssh/config` keeps the changes in RedShell and leaves the file alone;
  *Reset to ~/.ssh/config* drops them again.
- RedShell asks for SSH passwords, key passphrases and new host keys itself and can remember
  passwords and passphrases in the system keychain (`ssh.askpass`, OpenSSH 8.4 or newer). Each
  question shows in the window of the tab that asks, one at a time over any open dialog, and
  security key prompts show as a notice until they are done.
- The host editor shows whether a host's password is saved in the keychain and changes or
  removes it; renaming or deleting a host takes its password along.
- *Install Key on Server…* adds your public key to a host's `authorized_keys`, as `ssh-copy-id`
  does, and creates an ed25519 key first if you have none.
- SSH hosts carry port forwards (local, remote and SOCKS) that run as background tunnels: start
  and stop them from a host's *Port Forwarding* menu or *SSH Tunnels…*, open them with RedShell
  (`auto_start`), and see which hosts have one up in the sidebar. A failed tunnel says why and
  stays down until you start it again; quitting closes them all.
- The host editor has a *Port forwarding* section, a *Forward agent* switch (`forward_agent`) and
  a *Startup command* run after login, before the shell or the `attach_session` session.
- *Browse Files…* shows an SSH host's files over SFTP: from a host's menu, an SSH tab's menu, the
  folder button (Alt+F) in the *Connect to SSH Host* picker or *Browse SSH Host Files…* in the
  command palette. It sorts by name, size or date, downloads files and folders, uploads picked or
  dropped files, creates, renames and deletes, copies paths and opens a terminal in the folder
  shown. Transfers show progress, can be cancelled and keep going while you browse elsewhere or
  after the dialog closes.
  passwords and passphrases in the system keychain (`ssh.askpass`, OpenSSH 8.4 or newer).
- `redshell-server`, a headless server that keeps terminal sessions (shells, coding agents, SSH
  hosts) running on an always-on machine for the desktop and the RedShell Remote PWA. It has
  first-run setup, password sign-in with backoff, browser sessions and device tokens, a REST
  API and one WebSocket per client. See [docs/REMOTE.md](docs/REMOTE.md).
- Claude Code permission requests can be answered from any connected client, and Claude Code
  and Codex report when they finish or wait for input.
- `redshell-protocol`, the wire types shared by the server, the desktop and (as TypeScript) the
  PWA.
- RedShell Remote, the installable PWA of `redshell-server` for phones and browsers: an inbox
  of sessions that need you, full terminals with a composer and a key bar, approval sheets with
  diffs, new sessions in any folder, and a two-column layout on wide screens.
- A `[server]` section in `config.toml`, read only by the server.
- The server signs in with passkeys (Face ID, Touch ID, Windows Hello, security keys) without
  typing a name. Passkeys are named, listed with when they were last used, renamed and revoked
  under the account, and an account can turn password sign-in off while it has one;
  `redshell-server user reset-passkeys` gives the password back to someone who lost theirs.
- A desktop can be paired from a signed-in browser by typing the short code it shows, so it
  never sees the password.
- Web Push notifications from the server when an agent asks for approval, waits for input or
  finishes, when a program fails or raises a notification, chosen per browser and held back
  while you are typing into that session.
- The server's SSH hosts can be listed, added, edited and removed through its API, which
  writes `config.toml` in place and keeps its comments.
- RedShell Remote signs in with passkeys (also from the username field's autofill), approves or
  rejects a desktop's pairing code, turns notifications on per browser with a switch for each
  kind of event, and edits a host's port forwards, agent forwarding and startup command. On a
  server without an https address it leaves passkeys out and says why.
- Browser sessions are named after the browser and system they signed in from ("Safari on
  iPhone"), which also says who answered an approval.
- The desktop connects to RedShell servers: add them under *Settings → Servers* (`[remote]` in
  `config.toml`) and sign in with a password or by pairing from the browser, with the device
  token kept in the system keychain. A *Servers* section in the sidebar lists their sessions
  with what their agents are doing, starts new ones from the server's profiles, and renames or
  kills them.
- Server sessions open as tabs fed by the server: closing one only detaches, they come back on
  the next start, and an agent's pending approval shows above its terminal with *Allow*, *Deny*
  and *Answer in terminal*. A session in another tab that asks for approval or input raises a
  notice.
- *Send to Server* in an SSH host's menu sends the host to a server, without its identity file.

### Fixed
- A client that joined a server session while a full-screen program was up gets the screen back
  when the program exits, instead of a blank one.
- An approval answered in Claude Code's own dialog is settled by that very call finishing, so a
  second request Claude asks for in parallel stays open.
- A Codex `notify` program set in `~/.codex/config.toml` still runs for server sessions.
- A device or browser that only keeps a WebSocket open shows as recently seen.

### Security
- `redshell-server` accepts browser requests only from its own origin (exactly `public_url`
  when that is https), sends HSTS whenever clients use https, and needs `X-RedShell: 1` on
  every request that changes something (protocol version 2).
- Adding or removing a passkey, turning passkey-only on or off, approving a pairing and signing
  out another browser or device need a re-authentication within five minutes
  (`POST /api/auth/reauth`, error `reauth_required`). Turning passkey-only on ends the
  password's sign-ins, a password change drops waiting pairing approvals, and `user passwd`
  lists the user's passkeys and takes `--revoke-passkeys`.
- A revoked sign-in's WebSocket can no longer survive through a reused row id, and a pairing
  is handed out only while the sign-in that approved it holds.
- Pairing requests say whether they come from the approver's address.
- Strangers can no longer fill the server's passkey sign-ins or pairing requests, flood its log
  and audit log, or hold its connections: sign-in ceremonies are stateless, limits count IPv6
  by /64, bodies, names and connections are bounded, slow clients time out, and a TLS proxy on
  the same machine is trusted without `trusted_proxies`. The per-name sign-in backoff stops at
  2 minutes, and a passkey-only account's right password counts as a failed attempt.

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

[0.0.2]: https://github.com/redstone-md/RedShell/compare/v0.0.1...v0.0.2
[0.0.1]: https://github.com/redstone-md/RedShell/releases/tag/v0.0.1
