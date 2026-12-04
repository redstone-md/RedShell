# RedShell Server

`redshell-server` is RedShell without a window. It runs terminal sessions (shells, coding agents
such as Claude Code and Codex, SSH hosts) on an always-on machine, a Raspberry Pi for example,
and keeps them running whether or not anyone is connected. The desktop RedShell opens them as
tabs, and phones use RedShell Remote, the web app the server serves. The design behind it is in
[design/remote-server.md](design/remote-server.md).

A session is a terminal started from a profile: the server's default shell (`shell`), an agent
found on its `PATH` or in `[[agents.custom]]` (`agent:claude`), one of its SSH hosts
(`ssh:prod`), or a command line in a folder. Sessions
run as the server's user and keep running when every client is gone; one whose program exits
keeps its final screen until it is killed. They live as long as the server process does, so
stopping or restarting the server ends them all.

Every client shows the same screen. A session has the size of the client that typed into it
last, as with tmux's `window-size latest`; the first client to attach sizes it until someone
types, and the others show it at that size. Full-screen programs redraw when a new client changes
the size.

## Install

Every [release](https://github.com/redstone-md/RedShell/releases) carries `redshell-server` for
Linux on x86_64 and on aarch64 (64-bit Raspberry Pi OS), each as a `.deb` and a `.tar.gz`, and
for macOS as a universal `.tar.gz`, with RedShell Remote built into the binary. The Linux builds
need glibc 2.35 or newer, which Debian 12, Ubuntu 22.04 and later have.

### Debian package

```sh
sudo apt install ./redshell-server-<version>-linux-aarch64.deb
sudo systemctl enable --now redshell-server@$USER
sudo journalctl -u redshell-server@$USER    # the setup link of the first start
```

The package installs `/usr/bin/redshell-server` and the systemd unit `redshell-server@.service`,
and starts nothing by itself. The unit runs the server as the user named after the `@`, in that
user's home folder, so sessions see their files, SSH keys and agent sign-ins, and the server
keeps its state in their `~/.config/redshell-server`. Upgrading the package restarts the
instances that are running, which ends their sessions.

### Tarball

The `.tar.gz` holds the binary, the same unit file, and this document with the changelog and the
licence. On Linux, the unit expects the binary at `/usr/bin/redshell-server`:

```sh
sudo install -m 755 redshell-server /usr/bin/redshell-server
sudo install -m 644 redshell-server@.service /etc/systemd/system/
sudo systemctl daemon-reload
sudo systemctl enable --now redshell-server@$USER
```

On macOS, or to try it out, run `./redshell-server` in a terminal; Ctrl+C stops it and its
sessions.

### From source

```sh
(cd web && npm ci && npm run build)
cargo build --release -p redshell-server
./target/release/redshell-server              # same as `redshell-server serve`
```

RedShell Remote is embedded in the binary at build time from `web/dist`. Without it the server
serves a page that says so, and the API works as usual. When `web/dist` appears after the server
was built, run `cargo clean -p redshell-server` once so the next build embeds it; later builds of
the web app are picked up by themselves.

## First start

The server keeps everything in its config directory, which it makes private (0700): `--config
<dir>` or `REDSHELL_SERVER_CONFIG`, by default `~/.config/redshell-server` on Linux and
`~/Library/Application Support/redshell-server` on macOS.

| Path | What |
|---|---|
| `config.toml` | The desktop's configuration format with an extra `[server]` section. Written with comments on the first start. |
| `server.sqlite3` | Accounts, passkeys, sign-ins, push subscriptions and the VAPID key, the audit log and which sessions ran. |
| `run/` | Files that only live while the server runs, such as agent hook settings. |
| `shell-integration/` | The scripts that report a shell's folder and prompts. |

While there is no account, the server logs a one-time setup link that is valid for 30 minutes:

```
No account exists yet. Create the first one within 30 minutes at:

    https://box.tailnet.ts.net/setup?code=…
```

Open it, choose a name and a password of at least 10 characters, and that browser is signed in.
The link starts with `public_url` when it is set and with the listening address otherwise, so
set up how you reach the server (below) and restart it before you open the link; each start logs
a new one. Once a link has expired, the
server logs a new one the next time RedShell Remote asks whether setup is needed. You can also
create the account from a shell with `redshell-server user add <name>`.

### Command line

```
redshell-server [--config <dir>] [serve]
redshell-server user add <name> [--password-stdin]
redshell-server user passwd <name> [--password-stdin] [--revoke-passkeys]
redshell-server user remove <name>
redshell-server user reset-passkeys <name>
redshell-server user list
```

The `user` commands write to the database directly, so they also work while the server runs.
`--password-stdin` reads the password from the first line of standard input, for scripts.
`user passwd` signs the user out everywhere and lists the passkeys they keep, which still sign
in; `--revoke-passkeys` removes those too and turns passkey-only sign-in off, for a reset after a
lost device or a takeover. `user reset-passkeys` removes a user's passkeys and turns passkey-only
off, so their password works again.

### Configuration

The server reads `config.toml` as the desktop does: `[terminal]` (shell, environment,
scrollback), `[ssh]` (hosts, `~/.ssh/config`) and `[agents]` (extra arguments, custom agents)
mean the same thing (see [CONFIG.md](CONFIG.md)). Unlike the desktop, a file that does not parse
stops the server, and the server reads the file when it starts: restart it after you edit the
file by hand (`sudo systemctl restart redshell-server@$USER`), which ends its sessions. Changes
made through the hosts API apply at once. The `[server]` keys:

| Key | Default | Notes |
|---|---|---|
| `listen` | `"127.0.0.1:4747"` | Address and port. A non-loopback address is refused unless `tls_cert` and `tls_key` are set. |
| `public_url` | none | The https origin clients open, such as `https://box.tailnet.ts.net`. The setup and pairing links use it, passkeys need it, and when it is https, browsers may send changes from this origin only and the server sends HSTS. |
| `tls_cert`, `tls_key` | none | PEM certificate chain and private key for built-in TLS (rustls). |
| `trusted_proxies` | `[]` | Peer IP addresses whose `X-Forwarded-For` names the real client, for the sign-in backoff and the audit log. When it is empty, `public_url` is https and `listen` is loopback without TLS of its own, the server trusts `127.0.0.1` and `::1` (a TLS proxy on the same machine) and logs that it does. |
| `approval_timeout_secs` | `600` | How long an agent's permission request waits for an answer before the agent asks in its own terminal. |

## Reaching it

Keep the server on loopback and put a TLS proxy in front of it. HTTPS is not optional in
practice: passkeys and Web Push only work in a secure context, the session cookie is `Secure`,
and a desktop's device token would otherwise cross the network in the clear.

### Tailscale Serve (recommended)

Tailscale gives the machine a name and a certificate inside your tailnet, and nothing is exposed
to the internet:

```sh
tailscale serve --bg 4747
```

That proxies `https://<machine>.<tailnet>.ts.net` to `http://127.0.0.1:4747`. Tell the server
about it in `config.toml`:

```toml
[server]
listen = "127.0.0.1:4747"
public_url = "https://box.tailnet.ts.net"
```

and restart the server. Every client now arrives from the proxy on loopback, so the server trusts `X-Forwarded-For` from
`127.0.0.1` and `::1` and says so in its log; otherwise one client failing to sign in would slow
down sign-ins for everyone. Set `trusted_proxies` to the proxy's address when clients can reach
the port some other way.

That is all passkeys and push notifications need: `public_url` is https, and its host
(`box.tailnet.ts.net`) becomes the passkeys' relying party. From there, a complete setup is:

1. Start the server and open the setup link from its log on your phone, over the tailnet.
2. Under the account, add a passkey, and add a second one from your computer or a security key so
   losing the phone does not lock you out ([Passkeys](#passkeys)).
3. Add RedShell Remote to the home screen and turn on notifications ([The phone](#the-phone)).
4. On the desktop, add the server under *Settings → Servers* and sign in, or pair it from the
   phone ([The desktop](#the-desktop)).

### Cloudflare named tunnel

A named tunnel publishes the server on a hostname of a domain you have on Cloudflare, with no
open port at home:

```sh
cloudflared tunnel login
cloudflared tunnel create redshell
cloudflared tunnel route dns redshell shell.example.com
```

`~/.cloudflared/config.yml`:

```yaml
tunnel: redshell
credentials-file: /home/pi/.cloudflared/<tunnel id>.json
ingress:
  - hostname: shell.example.com
    service: http://127.0.0.1:4747
  - service: http_status:404
```

Run `cloudflared tunnel run redshell` (or install it as a service), set
`public_url = "https://shell.example.com"` and restart the server; as with Tailscale, it then
trusts the proxy on loopback. Cloudflare terminates TLS, so it sees the traffic; putting Cloudflare Access in front
adds a second sign-in.

### Built-in TLS

With a certificate of your own, the server can listen on the network directly:

```toml
[server]
listen = "0.0.0.0:443"
public_url = "https://shell.example.com"
tls_cert = "/etc/redshell-server/fullchain.pem"
tls_key = "/etc/redshell-server/privkey.pem"
```

Built-in TLS speaks HTTP/1.1 only. Keep `public_url` set: passkeys need it.

## Passkeys

Passkeys sign in with Face ID, Touch ID, Windows Hello, an Android screen lock or a security key,
with nothing to type and nothing to phish. They need `public_url` over https (or
`http://localhost` while developing); without it the passkey endpoints answer `unavailable`,
`/api/auth/info` reports `passkeys: false`, and RedShell Remote leaves passkeys out and says why.
The host of `public_url` is the relying party, so a passkey works for that address only: keep
`public_url` when you move the server, since a new host name needs new passkeys.

Add passkeys under the account while signed in, and name each one; the list shows when each was
last used, and each can be renamed or revoked. Registration asks for a discoverable passkey, so
*Sign in with a passkey* needs no name: the authenticator says whose it is. A desktop can sign in
with a passkey too, or be paired from a browser that signed in with one.

A ceremony lasts five minutes and can be finished once. Starting a sign-in needs no account, so
it stores nothing that strangers could use up: its state travels in the ceremony id, signed with
a key the server makes at start, and only finished sign-ins are remembered until they expire. A
registration's state stays on the server and can only be finished by the browser or device that
started it; when every place is taken, the oldest goes. Failed passkey sign-ins count against the
address like wrong passwords; starting one is free.

Adding or removing a passkey and turning passkey-only on or off need a recent re-authentication
(see the [security model](#security-model)).

**Passkey-only.** With at least one passkey, a user can turn password sign-in off. That ends
their sign-ins made with the password and the devices paired from one. From then on the right
password is answered with
`passkey_required` (a wrong one still with `invalid_credentials`, so strangers learn nothing, and
both count against the backoff), the password no longer re-authenticates, and revoking the last
passkey is refused until passkey-only is turned off, so nobody locks themselves out by accident.
Someone who lost every passkey gets their password back with
`redshell-server user reset-passkeys <name>` on the server.

## The desktop

The desktop RedShell lists its servers in `config.toml` under `[remote]` (see
[CONFIG.md](CONFIG.md#remote)) and manages them under *Settings → Servers*: add one by the
address you open RedShell Remote at, sign in, sign out and remove it. Each server shows where it
stands: connected (and as whom), signed out, unreachable, or running another protocol version,
which means one of the two needs an update. An address is `https://` unless it is on this
computer: plain `http://` is refused for any other host, since the password and the device token
would cross the network in the clear.

Signing in gives this computer its own device token, which it keeps in the system keychain (the
macOS Keychain, Windows Credential Manager, the Secret Service on Linux), never in
`config.toml`; without a working keychain the token lasts until RedShell quits. The token shows
under the account as *RedShell on* the computer's name and can be revoked there, which signs the
device out at once. *Sign out* revokes the token on the server too, and says so when the server
could not be told.

A connected server has a section in the sidebar (`servers` in `appearance.sidebar_sections`,
turned on when you add the first server) listing its sessions with what their agents are doing:
*needs approval*, *needs input*, *working*, *finished* or *exited*. "+" starts a session from the
server's profiles (its shells, agents and SSH hosts), and a session's menu opens, renames or
kills it. A session opens as a tab of its own, once in the whole app:

- Its screen comes from the server, which sizes it for the device that typed last, so it looks
  the same on every device attached to it.
- Closing the tab only detaches; the session keeps running on the server. *Kill* stops it for
  every device.
- An agent's pending approval stands above its terminal with *Allow*, *Deny* and *Answer in
  terminal*, and a session in another tab that asks for approval or input raises a notice with
  *Open*. A server that cannot be reached shows above its tabs while RedShell reconnects; the tabs
  come back with their screens as soon as it is reachable again.
- Tabs of server sessions come back on the next start like any other (with
  `history.restore_tabs`) and attach to their session again; one whose session is gone closes and
  says so.

The connection is one WebSocket per server, which reconnects by itself with a growing, jittered
delay of up to ten seconds.

*Send to Server* in an SSH host's menu copies the host to a server as the desktop connects to it,
without its identity file (a path on the desktop; the server connects with its own keys), and
asks before replacing a host of that name.

### Pairing

Instead of typing a password into the desktop, you can approve it from a browser that is signed
in already, with a passkey for example:

1. Under *Settings → Servers*, choose *Sign in with the browser instead*. The desktop asks the
   server for a pairing request (`POST /api/pair` with its name and system), shows the short code
   it gets, such as `KX7-4MP`, and opens `<public_url>/pair`.
2. In the browser, type that code. The page shows the device's name (as the device calls itself)
   and system, the address the request came from and whether that is your own address, and you
   approve or reject it. Approving needs a recent re-authentication.
3. The desktop polls its request with a secret only it holds and receives its device token, once.
   The device then shows under the account like any other.

The code is only ever typed: the pairing page has no link that fills it in, and the server refuses
a code that comes with a query string, so a request someone else started cannot be approved by
clicking a link. Someone can still send you a code and ask you to type it, which is why the page
warns that approving signs that device in as you, and says when the request came from somewhere
else. A request expires after 10 minutes. At most 64 requests wait at once and 4 per address (an
IPv6 /64), and past either limit a new one pushes out the oldest unanswered one. Starting,
polling and typing codes are rate-limited, and wrong codes slow down that user's further attempts.
The token is handed out only while the sign-in that approved it holds, and a password change
drops the approvals still waiting for their device. Requests, approvals, rejections and collected
tokens are in the audit log.

## The phone

RedShell Remote is the web app the server serves at `public_url`, made for a phone and laid out
in two columns on a wide screen. Its inbox puts the sessions that need you first, with what each
agent is doing; a session opens as a full terminal with a key bar and a composer for typing on a
phone, and a permission request opens as a sheet with the command or the diff. New sessions start
from the server's profiles in any folder, and the settings hold the server's SSH hosts with their
port forwards, agent forwarding and startup command, your passkeys, browsers and devices, desktop
pairing and notifications.

Install it from the browser: on iPhone and iPad, Safari's *Share → Add to Home Screen*; on
Android and desktop browsers, the browser's install option. Installed, it opens without the
browser's chrome, and its icon shows how many sessions need you where the system shows badges.

### Notifications

RedShell Remote can be told about a session while it is closed, through Web Push: when an agent
asks for approval or waits for input, when it finishes its turn, when a program exits with an
error, and when a program raises a notification (OSC 9 / 777). Each browser turns notifications
on for itself and chooses which of these it gets. On iPhone and iPad, notifications only work
once RedShell Remote is on the Home Screen, and like passkeys they need the app opened over https.

Nobody is sent a message about a session they typed into, from any device, in the last 30
seconds: they are looking at it. A message carries a short title and body and a link to the
session (`/s/<id>`); a newer one about the same session replaces the older notification. A
program's own notifications are pushed at most once every 10 seconds per session, so one that
prints OSC 9 in a loop cannot flood a phone.

The server makes its VAPID key on the first start and keeps it in its database. Messages are
encrypted for the browser (RFC 8291) in pure Rust, without OpenSSL. A subscription belongs to its
browser session and goes when that signs out; one its push service no longer knows is dropped.

A push endpoint comes from the browser, so the server treats it as input: it posts only to
`https` on port 443, to a host name that resolves to public addresses only (never loopback,
private, link-local, CGNAT or tailnet addresses, nor IPv6 ranges that lead to IPv4 ones: 6to4,
Teredo, NAT64; checked again on every send), with redirects and proxies off. Failures are logged
without the endpoint, a test message answers only whether it was taken, and an endpoint stays
with the account that subscribed it.

## Agents and approvals

The server knows what Claude Code and Codex are doing through their own extension points, so
sessions stay the real terminal programs the desktop shows.

- **Claude Code** starts with `--settings <file>`, a 0600 file in `run/` that adds HTTP hooks for
  PermissionRequest, PostToolUse, PostToolUseFailure, Notification, Stop and UserPromptSubmit.
  Your own settings and hooks still apply; these are added to them.
- **Codex** starts with `-c notify=["<redshell-server>", "hook", "codex"]`. After each turn Codex
  runs it with a JSON payload, which it posts to the server. That override replaces a `notify`
  set in your own `~/.codex/config.toml` (or `$CODEX_HOME/config.toml`), so the hook runs your
  program afterwards with the same payload.
- **Any program** can raise a notification with OSC 9 (`ESC ] 9 ; text BEL`), OSC 777
  (`ESC ] 777 ; notify ; title ; body BEL`) or the bell.

Agent states: `idle` (started), `working`, `needs_approval`, `needs_input` (Claude Code's idle and
question prompts) and `finished` (with the last message).

A permission request is held open and shown to every client subscribed to events. Claude Code
shows its own dialog at the same time, and the first answer wins: *allow*, *allow always*
(applies the rules Claude Code suggested), *deny*, or *answer in terminal* (no decision, so
Claude Code's dialog decides). Who answered is shown with the result: a device's name, a
browser's name such as `Safari on iPhone`, or `terminal`. When the user answers in Claude Code's
dialog, Claude Code does not close the server's request, so later hooks settle it as answered in
the terminal: PostToolUse or PostToolUseFailure for the same call (same tool and input) settles
that request, and UserPromptSubmit and Stop settle every request of the session. Another
PermissionRequest settles nothing, since Claude Code asks for parallel calls one after another.
After `approval_timeout_secs` a request is settled with no decision.

Hooks post to a second listener bound to 127.0.0.1 on a random port, which is never part of the
public listener. Every hook URL carries the session id and a random per-session token; for Codex
the URL travels in the session's environment (`REDSHELL_HOOK_URL`), not on a command line that
every user of the machine can read. The token is checked before a hook's body is read, and a body
is at most 1 MiB: a bigger PostToolUse is refused, and a request it would have settled is settled
by the agent's next prompt or stop.

## Security model

- No default account and no default password; the first account comes from the setup link in the
  log, or from the `user` command.
- Passwords are Argon2id hashes and need at least 10 characters; nothing else is enforced.
  Sign-in has the same error, and takes the same time, for an unknown name and a wrong password.
  After 3 failures per client address (an IPv6 /64) and per name, each attempt waits 1 s, 2 s,
  4 s, … after the last failure, up to 15 minutes for an address and 2 minutes for a name.
  Anyone who knows a name can earn its backoff and lock its owner out, so that one stays short,
  while guesses spread over many addresses still meet it. Every attempt is in the audit log;
  throttled ones are logged at most once a minute. A name longer than 64 characters is refused
  before anything records it, and password checks run one at a time, sign-ins apart from
  signed-in users, with at most 16 waiting before more are answered `rate_limited`.
- A signed-in browser or device re-authenticates before a change that could hand the account to
  whoever holds a stolen or forgotten session: adding or removing a passkey, turning passkey-only
  on or off, approving a pairing, signing out another browser or device, and changing the password
  of a passkey-only account (other accounts give the current password). Signing in with a password
  or passkey counts, and `POST /api/auth/reauth` does it again. It holds for five minutes;
  otherwise these answer `reauth_required` (403). A paired device starts without one.
- Tokens are 256-bit random values, and the database keeps only their SHA-256. Ids of accounts,
  browser sessions and devices are never used twice, and an open WebSocket stays open only while
  its own token is valid.
- Browsers get a `__Host-redshell-session` cookie (HttpOnly, Secure, SameSite=Strict) that lasts
  30 days from its last use; other clients get a named bearer device token, which does not
  expire. Both are listed under the account, a browser named after its User-Agent
  (`Safari on iPhone`), with when and from where it was last used (refreshed hourly, also while a
  WebSocket stays open), and can be revoked. Revoking one, signing out, and changing the password
  (which signs out everything else) close its open WebSockets at once; changes made with the
  `user` command, and a cookie that expires, close them within 30 seconds.
- A state-changing request (any method but GET, HEAD and OPTIONS) and the WebSocket upgrade are
  refused when they carry an `Origin` other than the server's own: exactly `public_url` when it
  is https; otherwise `public_url`, or `https://<Host>` when there is none, and `http://<Host>`
  only for a loopback host on a server without TLS of its own. A request with the session cookie
  and no `Origin` is refused too. Clients that are not browsers send no `Origin` and use bearer
  tokens.
- Every state-changing `/api` request carries the header `X-RedShell: 1`, from every client. A
  page of another site cannot add it without a CORS preflight, which the server never answers.
- Bodies are at most 16 KiB on endpoints that need no sign-in and 64 KiB on the others (1 MiB for
  agent hooks, whose token is checked first). A client gets 10 seconds for a request's headers,
  also between requests on a kept-alive connection, and 10 for a TLS handshake; at most 256
  connections are open at once, WebSockets included.
- Every `/api` endpoint needs a sign-in except `/api/auth/info`, `/api/auth/sign-in`,
  `/api/auth/passkey/*`, `/api/setup`, and starting and polling a pairing request. Responses never
  include password or token hashes. The log carries no command lines of sessions (their record in
  the database does), and the audit log is pruned of entries older than 180 days at start and
  then daily, as entries are written.
- Every response carries `Content-Security-Policy` (below), `X-Frame-Options: DENY`,
  `Referrer-Policy: no-referrer` and `X-Content-Type-Options: nosniff`, plus HSTS for a year when
  clients reach the server over https (built-in TLS or an https `public_url`). HSTS leaves out
  `includeSubDomains`: the server's name is often one of many under a domain it does not own, such
  as a tailnet's, whose other hosts may still serve plain http.

  ```
  default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:;
  font-src 'self' data:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none';
  base-uri 'none'; frame-ancestors 'none'; form-action 'self'
  ```

- Every user of a server is trusted with all of its sessions: there is no isolation between
  users, and sessions run as the server's user.

## Protocol

The wire types are in the `redshell-protocol` crate; its tests generate the TypeScript definitions
in `web/src/protocol/` (`index.ts` re-exports them with `PROTOCOL_VERSION`). JSON uses
`snake_case`, tagged unions carry a `type` field, and times are Unix milliseconds. Errors are an
`ApiError` (`{code, message, retry_after_secs?}`) with a matching status. `GET /api/auth/info`
reports the server's `protocol_version`, which goes up when a change would break an older client;
version 2 requires `X-RedShell: 1` on every state-changing request.

### REST

| Method and path | Body → response |
|---|---|
| `GET /api/auth/info` | → `ServerInfo`: version, protocol version, whether setup is needed, the password minimum, whether passkeys are offered |
| `POST /api/setup` | `SetupRequest` → `SignInResponse`, sets the cookie |
| `POST /api/auth/sign-in` | `SignInRequest` → `SignInResponse`: a cookie, or with `device_name` a `device_token` |
| `POST /api/auth/passkey/begin` | → `PasskeyChallenge` for `navigator.credentials.get()` (open) |
| `POST /api/auth/passkey/finish` | `PasskeySignInRequest` → `SignInResponse`: a cookie, or with `device_name` a `device_token` (open) |
| `POST /api/auth/sign-out` | → `{}`, revokes this cookie or token |
| `POST /api/auth/reauth` | `ReauthRequest` (`{method: "password", password}` or `{method: "passkey", ceremony, credential}`) → `ReauthResponse` |
| `POST /api/auth/reauth/passkey/begin` | → `PasskeyChallenge` for `navigator.credentials.get()`, with the user's passkeys |
| `GET /api/auth/me` | → `User` |
| `GET /api/account` | → `Account`: the user, passkey-only, how many passkeys, whether passkeys are offered, until when the last re-authentication holds |
| `POST /api/account/password` | `ChangePasswordRequest` → `{}` |
| `GET /api/account/passkeys` | → `Passkey[]` |
| `POST /api/account/passkeys/begin` | → `PasskeyChallenge` for `navigator.credentials.create()` |
| `POST /api/account/passkeys/finish` | `RegisterPasskeyRequest` → `Passkey` |
| `PATCH /api/account/passkeys/{id}` | `RenamePasskeyRequest` → `Passkey` |
| `DELETE /api/account/passkeys/{id}` | → `{}` |
| `PUT /api/account/passkey-only` | `PasskeyOnlyRequest` → `Account` |
| `GET /api/account/devices` | → `Device[]` |
| `DELETE /api/account/devices/{id}` | → `{}` |
| `GET /api/account/sessions` | → `BrowserSession[]` |
| `DELETE /api/account/sessions/{id}` | → `{}` |
| `GET /api/profiles` | → `Profile[]` |
| `GET /api/sessions` | → `SessionInfo[]` |
| `POST /api/sessions` | `CreateSessionRequest` → `SessionInfo` |
| `PATCH /api/sessions/{id}` | `RenameSessionRequest` → `SessionInfo` |
| `DELETE /api/sessions/{id}` | → `{}`, kills it |
| `GET /api/approvals` | → `Approval[]` waiting for an answer |
| `POST /api/approvals/{id}` | `ApprovalAnswer` → `{}` |
| `GET /api/fs/folders?path=<absolute>` | → `FolderListing`: up to 200 subfolders, for path completion |
| `POST /api/pair` | `PairRequest` → `PairStarted` (open, rate-limited) |
| `GET /api/pair/{id}` | with `Authorization: Bearer <poll_secret>` → `PairStatus` (open) |
| `GET /api/pair/{code}` | → `PairingInfo`: the waiting request a typed code names, and whether it came from the caller's address |
| `POST /api/pair/{code}/approve`, `/reject` | → `PairingInfo` (approving needs a recent re-authentication) |
| `GET /api/push/key` | → `PushKey`: the VAPID key to subscribe with |
| `GET /api/push/subscriptions` | → `PushSubscriptionInfo[]`: the user's subscriptions |
| `POST /api/push/subscriptions` | `PushSubscribeRequest` → `{}`: subscribes this browser |
| `PUT /api/push/subscriptions` | `PushEventsRequest` → `{}`: what a subscription is sent |
| `DELETE /api/push/subscriptions` | `PushEndpoint` → `{}` |
| `POST /api/push/test` | `PushEndpoint` → `{}` once the push service took a test message |
| `GET /api/hosts` | → `SshHost[]`: saved hosts (`origin: "redshell"`), then those only in `~/.ssh/config` (`"ssh_config"`) |
| `POST /api/hosts` | `SshHost` → `SshHost` (201) |
| `PUT /api/hosts/{name}` | `SshHost` → `SshHost`: saves over `name`, renaming it if the body says so |
| `DELETE /api/hosts/{name}` | → `{}` |
| `GET /api/ws` | WebSocket upgrade |

### SSH hosts

The hosts API reads and writes the server's `[[ssh.hosts]]` in `config.toml` in place: comments
and the rest of the file stay as they are, and new sessions and `GET /api/profiles` use a change
at once. Each edit starts from the file as it is on disk, so changes made to the file by hand
since the server started apply too, and a file that does not load is never written.

`SshHost` has no field for a secret, and a body with a field it does not have is refused. A host
is checked by the same rules as in the desktop's host editor (`redshell_core::settings::ssh`): a
unique name that does not start with `-`, an address that does not start with `-` (or none when
the name is a `~/.ssh/config` alias), a port from 1 to 65535, no control characters, a startup
command that does not start with `-` and closes its quotes, and port forwards with their ports, a
target unless they are SOCKS proxies, plain addresses, and a listening port no other forward of
the host takes. Names and addresses are at most 255 characters, paths, arguments and the startup
command at most 4,096, and lists at most 64 entries. Saving a host that is only in the server
user's `~/.ssh/config` (`PUT` under its own name) writes an entry with the fields that differ,
which ssh layers over the file's own. The audit log keeps a saved host's extra arguments and
startup command in full.

### WebSocket

One connection per client at `/api/ws`. Text frames are JSON, binary frames are terminal bytes:
two bytes of channel number (big-endian), then the bytes.

Client → server (`ClientMessage`):

| `type` | Fields | |
|---|---|---|
| `attach` | `session, cols, rows` | Answered by `attached`, then output frames. |
| `detach` | `channel` | Answered by `detached`. |
| `resize` | `channel, cols, rows` | The client's terminal size. |
| `input` | `channel, data` | Keys and pastes as text; binary frames carry any bytes. |
| `rename` | `session, name` | |
| `subscribe` | `sessions, events` | Session list and agent activity; replaces the last choice. |
| `approve` | `approval, decision, message?` | `allow`, `allow_always`, `deny`, `terminal`. |

Server → client (`ServerMessage`): `hello` (first, with the user), `attached` (channel, session,
snapshot), `snapshot` (a resync), `resized`, `detached`, `sessions` / `session_updated` /
`session_removed`, `approvals` / `approval_requested` / `approval_resolved` (with who answered),
`event` (approval requested, needs input, finished, notification, bell, exited) and `error`.

On `attached` and `snapshot`, reset the terminal, size it to `snapshot.cols` × `snapshot.rows` and
write `snapshot.data`; then write each output frame as it comes. The server's terminal answers the
program's queries (device attributes, cursor position, colours), so a client must not forward the
replies its own terminal emulator generates while drawing.

A snapshot is the screen and up to 2,000 lines of scrollback as ANSI text, followed by the state
a program set that the cells do not show: cursor position and pen, application cursor and keypad,
bracketed paste, mouse reporting and its encoding, focus reporting, cursor visibility and shape,
and the title. It is cut exactly where the live stream continues, so no output is lost or
repeated. Not carried: a scroll region, saved cursors and character sets, and, while a full-screen
program uses the alternate screen, the normal screen behind it; a client that joined while the
alternate screen was up therefore gets a fresh `snapshot` when the program leaves it. A client
that cannot keep up never slows the program or the other clients: each client has a small queue,
and when it is full that client's output is dropped and it gets a fresh `snapshot` once it catches
up.

The server pings every 30 seconds; a revoked credential's socket is closed with code 4001.

## Resource use

An idle server does no work: there are no timers while nothing happens, besides a WebSocket ping
every 30 seconds per connected client. Each session costs a PTY reader thread and a small event
thread, plus its scrollback. Output to a client is queued at most 32 chunks deep on each side of
the socket, and input waiting for a program that does not read it at most 4 MiB (more is refused
with an `error`). Measured on Linux x86_64 (release build): 8.8 MB resident at start, most of it
the binary's own pages, 11.5 MB with five idle shell sessions, and no CPU time at all over 15 idle
seconds. Each password check briefly takes 19 MiB for Argon2, which goes back to the OS
afterwards.
