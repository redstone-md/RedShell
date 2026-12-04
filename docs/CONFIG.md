# Configuration

RedShell reads `config.toml` from:

| OS | Path |
|---|---|
| Linux | `~/.config/redshell/config.toml` |
| macOS | `~/Library/Application Support/redshell/config.toml` |
| Windows | `%APPDATA%\redshell\config.toml` |

If `REDSHELL_HOME` is set, RedShell uses `$REDSHELL_HOME/config/` and `$REDSHELL_HOME/data/`
instead.

Every key is optional, and RedShell writes a commented template on first start. When you save
the file, changes apply immediately. If the file has an error, RedShell starts with the defaults
(or, when it was already running, keeps the settings it had) and shows the error with its line
and column in Settings. RedShell never writes a file that has an error: until you fix it,
changes made in the app apply but aren't saved.

Most options can also be changed in the Settings panel (`Ctrl+,`), which writes the same file.
It changes only the keys you changed and leaves your comments, the order of the keys and keys it
doesn't know alone; a key you never set is only added when its new value differs from the
default. Fonts are picked from the installed families (monospaced ones first), the shell from the shells
found on this computer, the background image from a file dialog, and each page has a *Reset to defaults* button (click twice) that resets only the
options on that page. The *Keybindings* page lists every command with its current key.

## `[appearance]`

| Key | Default | Notes |
|---|---|---|
| `theme` | `"redshell-dark"` | Any theme id. See *Themes* below. |
| `theme_light` / `theme_dark` | unset | When set, the theme follows the OS light/dark mode. |
| `font_family` | platform mono | Terminal font. |
| `font_fallbacks` | JetBrains Mono, Cascadia Code, … | Fonts tried for missing glyphs. |
| `font_size` | `14.0` | `Ctrl+=` / `Ctrl+-` zoom the current window without changing it; `Ctrl+0` returns to it. |
| `line_height` | `1.35` | Multiplier of the font size. |
| `letter_spacing` | `0` | Extra space between characters, in px (-4 to 32). |
| `font_weight` | `400` | |
| `bold_is_bright` | `false` | Bold text uses the bright ANSI colours. |
| `ui_font_family`, `ui_font_size` | platform UI font, `13` | Fonts for the app chrome. |
| `radius` | theme's `--radius` | Corner radius override, in px. |
| `padding` | `12` | Padding inside each pane, in px. |
| `cursor_style` | `"block"` | `block`, `bar`, `underline` or `hollow`. |
| `cursor_blink` | `true` | |
| `background_opacity` | `1.0` | How opaque the terminal background is in a `transparent` or `blurred` window. Has no effect in an `opaque` one. |
| `window_background` | `"opaque"` | `opaque`, `transparent` or `blurred` (acrylic on Windows, vibrancy on macOS, the KWin blur on Wayland; on X11 it is the same as `transparent`). Applies without a restart. |
| `background_image` | unset | Path to an image shown behind the terminal text, across every pane of the tab. `~/` is expanded. |
| `background_image_opacity` | `0.12` | How strongly the image shows over the terminal background colour. |
| `background_image_fit` | `"cover"` | `cover`, `contain`, `fill` or `none`. |
| `tab_bar` | `"top"` | `top` (in the title bar), `bottom` or `hidden`. The title bar with the sidebar toggle and window controls always stays at the top. |
| `show_sidebar` | `true` | |
| `sidebar_width` | `264` | In px, 160 to 640. Drag the sidebar's right edge to change it; double-click the edge to reset it. |
| `sidebar_sections` | `["sessions", "hosts"]` | Sidebar sections, shown in this order: `sessions` (open tabs), `shells`, `agents`, `hosts` (SSH), `servers` (sessions on RedShell servers, turned on with the first server), `multiplexer` (tmux/screen sessions on this computer and on the SSH hosts you have tabs on or that set `attach_session`) and `recent` (closed recorded sessions). Unknown names are ignored. |
| `show_status_bar` | `true` | |
| `inactive_pane_dim` | `0.35` | How much unfocused split panes are dimmed. |

The terminal area is layered like Windows Terminal: the theme's terminal background colour,
then the background image at `background_image_opacity`, then the text. Cells with the default
background are left unpainted, so the image shows through everywhere except under coloured
cells and the selection. In a `transparent` or `blurred` window the background colour is
painted at `background_opacity`, and the tab bar, sidebar and status bar slightly more opaque
so their text stays readable; an `opaque` window paints everything solid.

## `[terminal]`

| Key | Default | Notes |
|---|---|---|
| `shell` | `$SHELL` / `pwsh` | Program for new tabs. |
| `shell_args` | `["-l"]` for `*sh` shells | |
| `working_directory` | home | |
| `env` | `{}` | Extra environment variables. |
| `scrollback_lines` | `20000` | In-memory scrollback per pane. History on disk is separate. |
| `copy_on_select` | `false` | |
| `visual_bell` | `true` | |
| `term` | `"xterm-256color"` | |
| `shell_integration` | `true` | Loads RedShell's integration into bash, zsh, fish and PowerShell (see below). |
| `close_on_exit` | `"graceful"` | What happens to a pane when its program exits. `graceful` closes it on exit code 0, on 130 (what a shell reports after Ctrl+C) and on Windows' Ctrl+C status, and keeps it open to show the error otherwise. `always` and `never` do what they say. A pane that stays open offers Restart and Close. Typing `exit` in the only tab closes the window. |
| `paste_image_upload` | `true` | *Paste Image* (`Ctrl+V`, Windows `Alt+V`) uploads a clipboard image to the SSH host a pane runs on and types its path (see the [README](../README.md#pasting-images-into-remote-agents)). |

### Shell integration

With `shell_integration = true`, new local tabs running bash, zsh, fish, `pwsh` or `powershell`
load the matching script from [`shell-integration/`](../shell-integration) after the shell's
usual startup files. The scripts are built into RedShell and written to
`<data dir>/shell-integration`. It reports the working directory and the prompt and command
boundaries, as VS Code's terminal does:

* **bash** starts with `--init-file` pointing at a wrapper that runs `~/.bashrc`, or for a
  login shell `/etc/profile` and the first of `~/.bash_profile`, `~/.bash_login` and
  `~/.profile`.
* **zsh** starts with `ZDOTDIR` pointing at wrappers that run your own `.zshenv`, `.zprofile`
  and `.zshrc` from your `ZDOTDIR` (or home). `ZDOTDIR` is back to yours once `.zshrc` has run.
* **fish** gets `--init-command`, which runs after `config.fish`.
* **PowerShell** gets `-NoExit -Command` to dot-source the script after your profile. When
  the execution policy forbids scripts (Windows PowerShell's default `Restricted`), the shell
  starts without integration, just as it skips your profile.

RedShell only injects when `shell_args` is empty or holds nothing but `-l`/`--login`/`-i`
(`-NoLogo`/`-Login` for PowerShell). With any other argument, such as `-c`, `--norc` or
`-NoProfile`, the command line is used exactly as written. Other shells (cmd.exe, nu, WSL)
are never changed. On Windows, bash means Git Bash, MSYS2 or Cygwin; the `bash.exe` files that
launch WSL are left alone. fish 4 marks prompts by itself, so its script only adds what fish
leaves out. Sourcing a script yourself still works; it loads only once.

## `[safety]`

Each policy is one of:

* `always`;
* `multiple_tabs`, when more than one tab would close or a program is running (for a single
  tab this is the same as `running`);
* `running`, only when a program other than the shell is running: in the foreground on Linux
  and macOS, as a child of the shell on Windows. Agent and SSH tabs count as running while they
  are open; closing a tmux or screen tab only detaches from the session, so it never does;
* `never`.

A tab or pane whose programs have all exited closes without asking, whatever the policy.
Closing the last tab closes the window, so `confirm_close_window` decides whether that asks.

| Key | Default |
|---|---|
| `confirm_close_tab` | `"running"`. Also applies to closing a pane. |
| `confirm_close_window` | `"multiple_tabs"` |
| `confirm_quit` | `"multiple_tabs"`. Counts the tabs of every window. |
| `typed_confirmation` | unset. Set to a word, such as `"close"`, to make people type it before quitting or closing a window. |
| `confirm_multiline_paste` | `true`. Applies only when the shell has no bracketed paste. |

In every confirmation dialog, **Enter and Esc cancel**. You confirm by clicking the button or
pressing Ctrl+Enter (⌘+Enter on macOS).

## `[history]`

| Key | Default | Notes |
|---|---|---|
| `enabled` | `true` | Records every session to `data/history.sqlite3`. |
| `retain_days` | `30` | Recordings that ended more than this many days ago are deleted when RedShell starts. Pinned and open sessions are never deleted; `0` keeps everything forever. |
| `max_session_mib` | `64` | Raw bytes kept per session. When a session goes over, its oldest output is trimmed. |
| `restore_tabs` | `true` | Reopens the tabs from the last run. Tabs attached to a tmux or screen session attach to it again; a session you picked is not created again if it is gone (the tab shows the error instead). A `tmux` started by hand inside a shell tab is not tracked: use `multiplexer.auto_attach_local` or attach from the sidebar. |
| `restore_scrollback` | `true` | Replays the recorded output into restored tabs. |

## `[multiplexer]`

| Key | Default | Notes |
|---|---|---|
| `preferred` | `"tmux"` | `tmux` or `screen`. |
| `windows_backend` | `"auto"` | `auto` uses a native `tmux.exe` (MSYS2/Cygwin) and falls back to WSL. `native` or `wsl` force one. |
| `wsl_distribution` | default distro | |
| `auto_attach_local` | `false` | Runs every new local tab inside a multiplexer session, so tabs stay alive through restarts. After a reboot (sessions gone) the tabs start fresh sessions, in the directory each tab was opened in. |

### Native tmux (control mode)

The `mux.attach_native` command (*Open tmux Session as Tabs…*) lists the tmux sessions on this
computer and on every SSH host, plus a *New tmux session* entry per target. It attaches with
`tmux -C new-session -A -s NAME`, run locally, through WSL or as `ssh HOST tmux -C …`, and shows
each tmux window as a tab and each pane as a native pane. After a restart the session is
re-attached with `tmux -C attach-session -t =NAME`, which never creates it. Bind it like any other command:

```toml
[keybindings]
"ctrl-shift-alt-m" = "mux.attach_native"
```

Closing a native tab asks *Detach* (default, also used when `safety.confirm_close_tab = "never"`)
or *Kill window*. Sessions attached natively at exit are attached again on the next start, with
every window as a tab and their current content. A session that no longer exists is reported and
not created again. Requirements: tmux 3.2 or newer on the target, and for SSH hosts either `ssh.askpass`
(below), which lets RedShell ask for passwords and new host keys, or authentication that works without a
prompt (keys, agent, `ControlMaster`), because the control client has no terminal.

## `[ssh]`

```toml
[ssh]
program = "ssh"            # any OpenSSH-compatible client
import_ssh_config = true   # list Host entries from ~/.ssh/config
keep_alive_secs = 30
askpass = true             # RedShell answers ssh's password, passphrase and host key prompts

[[ssh.hosts]]
name = "prod"
host = "prod.example.com"
user = "deploy"
port = 22
identity_file = "~/.ssh/id_ed25519"
jump_host = "bastion"
extra_args = ["-o", "ServerAliveCountMax=3"]
forward_agent = true       # ssh -A in the host's tabs
startup_command = "cd /srv/app"   # runs after login, before the shell or the session
multiplexer = "tmux"       # used by the tmux/screen manager for this host
attach_session = "main"    # connect straight into `tmux new -A -s main`
group = "Work"             # the folder the host is listed under in the sidebar
tags = ["work"]

[[ssh.hosts.forwards]]     # localhost:5433 reaches db.internal:5432 as prod sees it
label = "Postgres"
bind_port = 5433
target_host = "db.internal"
target_port = 5432
auto_start = true          # opened when RedShell starts

[[ssh.hosts.forwards]]     # port 9000 on prod reaches port 3000 here
kind = "remote"
bind_port = 9000
target_host = "localhost"
target_port = 3000

[[ssh.hosts.forwards]]     # a SOCKS proxy on localhost:1080
kind = "dynamic"
bind_port = 1080
```

You rarely need to write these entries by hand: *Add SSH Host…* (the "+" next to the sidebar's
SSH hosts) and *Edit…* in a host's right-click menu open a dialog with every field, and it saves
the entry here, keeping your comments. `ssh_config_path` uses another file than `~/.ssh/config`
(an absolute path): RedShell lists its `Host` entries, and every ssh it starts reads it instead of
`~/.ssh/config` and the system-wide file (`ssh -F`).

A host whose `name` is a `Host` alias in `~/.ssh/config` connects through that alias, so the
file's options apply, and the fields set here are passed on top of them (`port`, `user`, an
`identity_file`, and `host` as `HostName`). `host` can then stay empty. Editing a host that is
only in `~/.ssh/config` saves such an entry with just the fields you changed and leaves the file
alone; *Reset to ~/.ssh/config* in its menu deletes the entry again.

`startup_command` is shell code run on the host right after login, in the tab's terminal, and the
tab then carries on with what it would get without one: the `attach_session` multiplexer session
if the host has one, otherwise a login shell. So with both set, the command runs on every connect
and the session is joined once it is done; leave `attach_session` empty to stay in a shell. The
command may not start with `-`. `forward_agent` passes your local ssh agent to the host's tabs
only, never to background connections or tunnels.

### Port forwards

Each `[[ssh.hosts.forwards]]` entry is a tunnel RedShell keeps open with a background `ssh -N`:

| Key | Default | Notes |
|---|---|---|
| `kind` | `"local"` | `local` (`-L`): a port here reaches `target` as the host sees it. `remote` (`-R`): a port on the host reaches `target` as this computer sees it. `dynamic` (`-D`): a SOCKS proxy here. |
| `bind_address` | ssh's default (loopback) | Where the port listens; `0.0.0.0` or `*` opens it to the network (for `remote`, only if the server's `GatewayPorts` allows it). |
| `bind_port` | — | 1–65535. |
| `target_host`, `target_port` | — | Where connections go; `local` and `remote` only. |
| `label` | — | The name the menus show instead of the ports. |
| `auto_start` | `false` | Open the tunnel when RedShell starts. |

Start and stop tunnels from a host's right-click menu (*Port Forwarding*) or the *SSH Tunnels…*
command, which lists every forward of every host with its state; Enter starts or stops the
selected one and the list stays open. A `local` or `dynamic` tunnel is up once its port takes
connections, which ssh opens after logging in. A `remote` tunnel's port is on the host, so it counts
as up once ssh has run for a moment and fails later if the host refuses the forward (or, after a
password dialog, the login). A host with a tunnel up has a small mark in the sidebar. The
first time a tunnel comes up, and whenever one fails, a notification says so, with ssh's reason for
a failure. A tunnel is never restarted on its own: start it again once the cause is fixed. Editing
or removing a forward, or its host, stops its tunnel, and quitting RedShell stops them all. On
Linux and Windows they also end when RedShell is killed or crashes; on macOS they keep running
then, and the next start reports their ports as in use until you end the leftover `ssh -N`
processes.

Tunnels ask for passwords in the active window (with `askpass` on), use `keep_alive_secs` (30
seconds when it is 0), exit as soon as their forward can't be set up (`ExitOnForwardFailure`), and
never share a connection through `ControlMaster`, so stopping one really closes it.

*Browse Files…* connects the same way: its ssh runs the host's `sftp` subsystem, asks for
passwords in the active window, uses `keep_alive_secs` (30 seconds when it is 0) and leaves out
the host's forwards and `RemoteCommand`, as the `sftp` command does. It has no settings of its own.

### Passwords and passphrases

With `askpass` on, RedShell is the program ssh asks for passwords, key passphrases and new host
keys (`SSH_ASKPASS`), so it can fill in what it remembers and ask in its own dialog instead of the
terminal. Secrets you choose to remember are kept in the operating system's keychain, never in
`config.toml`: Windows Credential Manager, the macOS login keychain, or the Secret Service (GNOME
Keyring, KWallet) on Linux. Each is an item of service `RedShell` named `ssh-password:<host name>`
or `ssh-passphrase:<key path>`. Without a keychain (no Secret Service running) nothing is remembered.

Each question appears in the window of the tab whose ssh asks (questions no tab owns, such as a
key install or a tunnel, go to the active window), one at a time and on top of any dialog already open, which
stays as it was. Enter answers and Escape cancels; a new host key is trusted only with a click or
Ctrl/⌘+Enter. A notice such as "touch your security key" stays in a corner until ssh is done, and
closing a tab cancels what its ssh was asking. The host editor's *Password* row shows whether a
password is saved and changes or removes it on Save; renaming a host moves its password, deleting
it removes it, and *Reset to ~/.ssh/config* keeps it.

*Install Key on Server…* (a host's right-click menu, or *Save & Install Key…* in the editor) adds
your public key to the host's `~/.ssh/authorized_keys`, like `ssh-copy-id`: the host's
`identity_file`, else the first of `~/.ssh/id_ed25519`, `id_ecdsa` and `id_rsa`, else, once you
agree, a new `~/.ssh/id_ed25519` without a passphrase (an existing key is never replaced). The
key is added once and the file is created private to you; a host without an `identity_file` then
gets the installed key as its own.

A saved password is only given to the host it was saved for, never to a ProxyJump host on the
way, and one the host refuses is not used again until you enter a new one. Background connections
(the tmux listings in the sidebar, Paste Image uploads) use saved passwords and passphrases but
never ask, and they skip keyboard-interactive logins such as one-time codes.

This needs OpenSSH 8.4 or newer (`SSH_ASKPASS_REQUIRE`). Older clients, among them the OpenSSH
8.1 that ships with Windows 10, keep prompting in the terminal and background connections need
key or agent authentication; install a newer Win32-OpenSSH release and point `program` at it
to get the dialogs. Only `ssh` processes RedShell starts for a host get the askpass setting:
`ssh` or `git` run inside a local shell keep prompting in the terminal. `askpass = false` turns
all of this off.

## `[agents]`

```toml
[agents]
hide_missing = false
args = { claude = ["--model", "opus"], codex = ["--full-auto"] }

[[agents.custom]]
id = "my-agent"
name = "My Agent"
command = "my-agent"
args = ["--tui"]
env = { MY_AGENT_MODE = "fast" }
```

## `[plugins]`

```toml
[plugins]
disabled = ["hello"]
search_paths = ["~/src/my-redshell-plugins"]
```

## `[updates]`

| Key | Default | Notes |
|---|---|---|
| `check` | `true` | Asks GitHub for a newer release a few seconds after start, then once a day. |

When a newer release exists, a notification offers *Download*, which opens the release page,
and *Skip this version*, which stops background checks from mentioning that version again.
RedShell never downloads or installs anything itself: pre-1.0 builds are not code-signed, so
you install updates by hand. The request is an anonymous call to the GitHub API that sends only
`RedShell/<version>` as its user agent. The time of the last check and the skipped version are
kept in `data/update.json`, so restarting doesn't check again within a day, and a failed check
waits a day as well. The *Check for Updates* command in the palette checks right away,
whatever this setting says, and also reports when you are up to date or the check fails.

Releases are compared by version (`v0.0.10` is newer than `v0.0.9`). A pre-release tag such as
`v0.1.0-beta.1` is only offered to builds that are pre-releases themselves.

## `[remote]`

The RedShell servers this computer opens sessions of. *Settings → Servers* adds and removes
them; see [REMOTE.md](REMOTE.md#the-desktop).

```toml
[[remote.servers]]
name = "Pi"
url = "https://box.tailnet.ts.net"
```

| Key | Notes |
|---|---|
| `name` | What the sidebar and the tabs call it. |
| `url` | The address you open RedShell Remote at. Plain `http://` works only for a server on this computer. |

The device token of each server is kept in the system keychain, not here.

## `[server]`

Read only by `redshell-server` from its own config directory; the desktop ignores it. See
[REMOTE.md](REMOTE.md#configuration) for running the server.

| Key | Default | Notes |
|---|---|---|
| `listen` | `"127.0.0.1:4747"` | Address and port. A non-loopback address is refused unless `tls_cert` and `tls_key` are set. |
| `public_url` | none | The https origin clients open, such as `https://box.tailnet.ts.net`. The setup and pairing links use it, passkeys need it, and when it is https, browsers may send changes from this origin only and the server sends HSTS. |
| `tls_cert`, `tls_key` | none | PEM certificate chain and private key for built-in TLS. |
| `trusted_proxies` | `[]` | Peer IP addresses whose `X-Forwarded-For` names the real client, for the sign-in backoff and the audit log. When it is empty, `public_url` is https and `listen` is loopback without TLS of its own, the server trusts `127.0.0.1` and `::1` (a TLS proxy on the same machine, such as Tailscale Serve or cloudflared). |
| `approval_timeout_secs` | `600` | How long an agent's permission request waits for an answer before the agent asks in its own terminal. |

## `[keybindings]`

Keys use GPUI's syntax: `ctrl-shift-t`, `ctrl-alt-1`, `f11`, or `ctrl-k ctrl-t` for a chord. The value is
a command id, which the palette shows. An empty value removes a default binding. A chord holds its
first key back from the shell for up to a second, so the defaults use none.

```toml
[keybindings]
"ctrl-t" = "tab.new"
"ctrl-shift-t" = ""          # unbind
"ctrl-alt-a" = "agent.launch"
"ctrl-alt-c" = "hello.greet" # plugin commands work too
```

## Themes

* **Built in:** `redshell-dark`, `redshell-light`, `neutral-dark`, `neutral-light`, `nebula`,
  `catppuccin-mocha`, `tokyo-night`, `nord`, `gruvbox-dark`, `rose-pine`, `solarized-light`.
* **tweakcn / shadcn CSS:** put `mytheme.css` in `config/themes/`. Its `:root` and `.dark`
  blocks become `mytheme-light` and `mytheme-dark`. oklch, hsl, bare `H S% L%`, hex and rgb
  colours are all accepted, blocks may be nested in `@layer`, `var(--x)` references (with
  fallbacks) are resolved, a `prefers-color-scheme: dark` media block counts as `.dark`, and
  values RedShell cannot evaluate (such as `color-mix()`) keep the default. RedShell also reads these optional variables: `--terminal-background`,
  `--terminal-foreground`, `--terminal-cursor`, `--terminal-selection` and
  `--terminal-ansi-0` … `--terminal-ansi-15`.
* **TOML:** set `id`, `name`, `appearance` and `radius`, plus `[ui]` (shadcn token names) and
  `[terminal]` (`foreground`, `background`, `cursor`, `cursor-text`, `selection`,
  `ansi-0`…`ansi-15`). Any missing token falls back to the shadcn neutral palette.
* **From the clipboard:** copy the CSS on tweakcn.com and run *Import tweakcn Theme from
  Clipboard*.
