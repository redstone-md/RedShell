# RedShell Server

`redshell-server` is RedShell without a window. It owns terminal sessions (shells, coding
agents such as Claude Code and Codex, SSH hosts) on an always-on machine, a Raspberry Pi for
example, and keeps them running whoever is connected. The desktop RedShell attaches to them like
to any tab, and phones use RedShell Remote, the PWA the server serves. The design behind it is
[design/remote-server.md](design/remote-server.md).

## Running it

```sh
cargo build --release -p redshell-server
./target/release/redshell-server              # same as `redshell-server serve`
```

The PWA is embedded in the binary at build time from `web/dist`. Build it first with
`npm ci && npm run build` in `web/`; without it the server serves a page that says so, and the
API works as usual. When `web/dist` appears after the server was built, run
`cargo clean -p redshell-server` once so the next build embeds it; later PWA builds are picked
up by themselves.

On the first start there is no account, and the server logs a one-time setup link that is valid
for 30 minutes:

```
No account exists yet. Create the first one within 30 minutes at:

    https://box.tailnet.ts.net/setup?code=…
```

Open it, choose a name and a password, and that browser is signed in. Once a link has expired,
the server logs a new one the next time the app asks whether setup is needed. You can also
create the account from a shell with `redshell-server user add <name>`.

Everything the server keeps lives in its config directory (`--config <dir>`, or
`REDSHELL_SERVER_CONFIG`, default `~/.config/redshell-server`), which it makes private (0700):

| Path | What |
|---|---|
| `config.toml` | The desktop's configuration format with an extra `[server]` section. |
| `server.sqlite3` | Accounts, passkeys, sign-ins, push subscriptions and the VAPID key, the audit log and which sessions ran. |
| `run/` | Files that only live while the server runs, such as agent hook settings. |
| `shell-integration/` | The scripts that report a shell's folder and prompts. |

### Command line

```
redshell-server [--config <dir>] [serve]
redshell-server user add <name> [--password-stdin]
redshell-server user passwd <name> [--password-stdin] [--revoke-passkeys]
                                       # also signs the user out everywhere
redshell-server user remove <name>
redshell-server user reset-passkeys <name>              # removes them; the password works again
redshell-server user list
```

The `user` commands write to the database directly, so they also work while the server runs.
`--password-stdin` reads the password from the first line of standard input, for scripts.
`user passwd` lists the passkeys the user keeps, which still sign in; `--revoke-passkeys` removes
them too (and turns passkey-only off), for a reset after a lost device or a takeover.

### Configuration

The server reads `config.toml` like the desktop does: `[terminal]` (shell, environment,
scrollback), `[ssh]` (hosts, `~/.ssh/config`) and `[agents]` (extra arguments, custom agents)
mean the same thing. Unlike the desktop, a file that does not parse stops the server. The
`[server]` keys:

| Key | Default | Notes |
|---|---|---|
| `listen` | `"127.0.0.1:4747"` | Address and port. A non-loopback address is refused unless `tls_cert` and `tls_key` are set. |
| `public_url` | none | The HTTPS origin clients open (`https://box.tailnet.ts.net`). The setup and pairing links use it, browsers may only send requests from it (when it is https), it turns on HSTS, and passkeys need it. |
| `tls_cert`, `tls_key` | none | PEM certificate chain and key for built-in TLS (rustls). |
| `trusted_proxies` | `[]` | Peer addresses whose `X-Forwarded-For` names the real client, for sign-in throttling and the audit log. Empty with an https `public_url` and a loopback `listen` without TLS: `127.0.0.1` and `::1` (a TLS proxy on the same machine), which the log says at start. |
| `approval_timeout_secs` | `600` | How long an agent's permission request waits for an answer before the agent asks in its terminal. |

## Reaching it from a phone

Keep the server on loopback and put a TLS proxy in front of it. HTTPS is not optional in
practice: passkeys (WebAuthn) and Web Push only work in a secure context, the session cookie is
`Secure`, and a desktop's bearer token would otherwise cross the network in clear.

### Tailscale Serve (recommended)

Tailscale gives the machine a name and a certificate inside your tailnet, and nothing is
exposed to the internet.

```sh
tailscale serve --bg 4747
```

That proxies `https://<machine>.<tailnet>.ts.net` to `http://127.0.0.1:4747`. Tell the server
about it in `config.toml`:

```toml
[server]
listen = "127.0.0.1:4747"
public_url = "https://box.tailnet.ts.net"
trusted_proxies = ["127.0.0.1", "::1"]
```

Without `trusted_proxies` every client would look like `127.0.0.1`, and a failing client would
slow down sign-ins for everyone instead of only for itself, so with this setup (an https
`public_url`, a loopback `listen`, no TLS of its own) the server trusts loopback unless you name
the proxy, and logs that it does. Name it when clients can reach the port some other way.

That address is all passkeys and push notifications need: `public_url` is `https`, and its
host (`box.tailnet.ts.net`) becomes the passkeys' relying party. A complete setup:

1. `tailscale serve --bg 4747` on the server, and the `[server]` section above.
2. Start the server and open the setup link from its log on your phone, over the tailnet.
   Choose a name and a password.
3. Under the account, add a passkey: the phone offers Face ID or its screen lock. Add one from
   your computer too, or a security key, so losing the phone does not lock you out.
4. Turn on passkey-only sign-in if you like; the password then stops working until you turn it
   off or run `redshell-server user reset-passkeys <name>` on the server.
5. Add the PWA to the home screen (on iPhone push needs that) and allow notifications.
6. On the desktop, add the server under *Settings → Servers* and choose *Sign in with the browser
   instead*: type the code it shows into the browser where you are signed in.

Keep `public_url` once passkeys exist: they belong to that host name, and a new one needs new
passkeys.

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

Run `cloudflared tunnel run redshell` (or install it as a service), and set
`public_url = "https://shell.example.com"` and `trusted_proxies = ["127.0.0.1", "::1"]`.
Cloudflare terminates TLS, so it sees the traffic; putting Cloudflare Access in front adds a
second sign-in.

### Built-in TLS

With a certificate of your own, the server can listen on the network directly:

```toml
[server]
listen = "0.0.0.0:443"
public_url = "https://shell.example.com"
tls_cert = "/etc/redshell-server/fullchain.pem"
tls_key = "/etc/redshell-server/privkey.pem"
```

## Sessions

A session is a terminal on the server, started from a profile: the default shell (`shell`),
an agent found on the server's `PATH` or in `[[agents.custom]]` (`agent:claude`), an SSH host
(`ssh:prod`), or a command line with a folder. Sessions keep running when every client is
gone; one that exits keeps its final screen until it is killed.

The session has the size of the client that typed into it last (tmux's `window-size latest`);
the first client to attach sizes it until someone types. Other clients get a `resized` message
and show the session at that size.

A client that attaches gets a snapshot, then the live output. The snapshot is the screen and up
to 2,000 lines of scrollback as ANSI text, followed by the state a program set that the cells do
not show: cursor position and pen, application cursor and keypad, bracketed paste, mouse
reporting and its encoding, focus reporting, cursor visibility and shape, and the title. It is
cut exactly where the live stream continues, so no output is lost or repeated. Not carried: a
scroll region, saved cursors and character sets, and while a full-screen program uses the
alternate screen, the normal screen behind it. A client that joined while the alternate screen
was up therefore gets a fresh `snapshot` when the program leaves it. Full-screen programs redraw
on the resize a new client causes.

A client that cannot keep up never slows the program or the other clients: each client has a
small queue, and when it is full that client's output is dropped and it gets a fresh snapshot
(`snapshot` message) once it catches up.

## Agents

The server knows what Claude Code and Codex are doing through their own extension points, so
sessions stay the real terminal programs the desktop shows.

- **Claude Code** starts with `--settings <file>`, a 0600 file in `run/` that adds HTTP hooks
  for PermissionRequest, PostToolUse, PostToolUseFailure, Notification, Stop and
  UserPromptSubmit. The user's own settings and hooks still apply; ours are added to them.
- **Codex** starts with `-c notify=["<redshell-server>", "hook", "codex"]`. After each turn
  Codex runs it with a JSON payload, which it posts to the server. That override replaces a
  `notify` set in your own `~/.codex/config.toml` (or `$CODEX_HOME/config.toml`), so the hook
  runs your program afterwards with the same payload.
- **Any program** can raise a notification with OSC 9 (`ESC ] 9 ; text BEL`), OSC 777
  (`ESC ] 777 ; notify ; title ; body BEL`) or the bell.

Hooks post to a second listener bound to 127.0.0.1 on a random port, which is never part of the
public listener. Every hook URL carries the session id and a random per-session token; the
token for Codex travels in the session's environment (`REDSHELL_HOOK_URL`), not on a command
line that every user of the machine can read. The token is checked before a hook's body is
read, and a body is at most 1 MiB: a PostToolUse bigger than that is refused, and a request it
would have settled is settled by the agent's next prompt or stop.

A permission request is held open and shown to every client subscribed to events. Claude shows
its own dialog at the same time, and the first answer wins: *allow*, *allow always* (applies the
rules Claude suggested), *deny*, or *answer in terminal* (no decision, so Claude's dialog
decides). When the user answers in Claude's dialog, Claude does not close our request, so later
hooks settle it as answered in the terminal: PostToolUse or PostToolUseFailure for the same call
(same tool and input) settles that request, UserPromptSubmit and Stop settle every request of the
session. Another PermissionRequest settles nothing, since Claude asks for parallel calls one after
another. After `approval_timeout_secs` a request is settled with no decision.

Agent states: `idle` (started), `working`, `needs_approval`, `needs_input` (Claude's idle and
question prompts), `finished` (with the last message).

## Passkeys

Passkeys sign in with Face ID, Touch ID, Windows Hello, an Android screen lock or a security
key, with nothing to type and nothing to phish. They need the server's address in
`public_url`, over `https` (or `http://localhost` while developing); without it the passkey
endpoints answer `unavailable` and `/api/auth/info` reports `passkeys: false`. The host of
`public_url` is the relying party, so a passkey works for that address only: keep it when
you move the server.

Add passkeys under the account while signed in, and name each one; the list shows when each
was last used, and each can be renamed or revoked. Registration asks for a discoverable
passkey, so "Sign in with a passkey" needs no name: the authenticator says whose it is. A
desktop can sign in with a passkey too (it names itself with `device_name` and gets a device
token), or be paired from a browser that signed in with one.

A ceremony lasts five minutes and is finished once. Starting a sign-in needs no account, so it
stores nothing that strangers could use up: its state travels in the ceremony id, signed with a
key the server makes at start, and only finished sign-ins are remembered until they expire. A
registration's state stays on the server and can only be finished by the browser or device that
started it; when every place is taken, the oldest goes. Failed passkey sign-ins count against
the address like wrong passwords; starting one is free.

Adding or removing a passkey and turning passkey-only on or off need a recent
re-authentication (see the security model).

**Passkey-only.** With at least one passkey, a user can turn password sign-in off. That ends
their other sign-ins made with the password, and devices paired from one; sign-ins from before
this version count as password sign-ins. Then the right password is answered with
`passkey_required` (a wrong one still with `invalid_credentials`, so strangers learn nothing,
and both count against the backoff), the password no longer re-authenticates, and revoking the
last passkey is refused until passkey-only is turned off: a user cannot lock themselves out by
accident. Someone who
lost every passkey gets their password back with `redshell-server user reset-passkeys <name>`
on the server, which removes their passkeys and turns passkey-only off.

## Notifications

The PWA can be told about a session while it is closed, through Web Push: when an agent asks
for approval or waits for input, when it finishes its turn, when a program exits with an error,
and when a program raises a notification (OSC 9 / 777). Each browser chooses which of these it
gets. Nobody is sent a message about a session they typed into, from any device, in the last
30 seconds: they are looking at it. A message carries a short title and body, the session, and
a link to it (`/s/<id>`); a newer one about the same session replaces the older notification.
A program's own notifications are pushed at most once every 10 seconds per session, so one that
prints OSC 9 in a loop cannot flood a phone.

The server makes its VAPID key on the first start and keeps it in its database. Messages are
encrypted for the browser (RFC 8291) in pure Rust, so nothing about them needs OpenSSL. Push
works in a secure context only, so like passkeys it needs `public_url` over `https`; on iPhone
the PWA has to be added to the home screen first. A subscription belongs to its browser session
and goes when that signs out; one its push service no longer knows is dropped.

A push endpoint comes from the browser, so the server treats it as input: it posts only to
`https` on port 443, to a host name that resolves to public addresses only (never loopback,
private, link-local, CGNAT or tailnet addresses, nor IPv6 ranges that lead to IPv4 ones: 6to4,
Teredo, NAT64; checked again on every send), with redirects and proxies off. Failures are logged
without the endpoint, a test message answers only whether it was taken, and an endpoint stays
with the account that subscribed it.

## Pairing a desktop

The desktop can sign in with a name and password, or be approved from a browser that is signed
in already, with a passkey for example, so the desktop never sees a password:

1. The desktop asks for a pairing request (`POST /api/pair` with its name and system) and shows
   the short code it gets, such as `KX7-4MP`, then opens `<public_url>/pair`.
2. In the browser, you type that code. The page shows the device's name (as the device calls
   itself) and system, the address the request came from and whether that is your own address
   (`same_address`), and you approve or reject it. Approving needs a recent re-authentication.
3. The desktop polls its request with the secret only it holds and receives its device token,
   once. The device then shows under the account like any other.

The code is only ever typed: the pairing page has no link that fills it in, and the server
refuses a code that comes with a query string, so a request someone else started cannot be
approved by clicking a link. Someone can still send you a code and ask you to type it, which is
why the page warns that approving signs that device in as you, and says when the request came
from somewhere else. A request expires after 10 minutes. Requests are rate-limited per address;
at most 64 wait at once and 4 per address (an IPv6 /64), and past either a new one pushes out the
oldest unanswered one. Wrong codes slow down further attempts of that user. The token is handed
out only while the sign-in that approved it holds, and a password change drops the approvals
waiting for their device. Requests, approvals, rejections and collected tokens are in the audit
log.

## The desktop

The desktop RedShell lists its servers in `config.toml` under `[remote]` (see
[CONFIG.md](CONFIG.md#remote)) and manages them under *Settings → Servers*: add one by the
address you open its web app at, sign in, sign out and remove it. Each server shows where it is:
connected (and as whom), signed out, unreachable, or running another protocol version, which
means one of the two needs an update. An address is `https://` unless it is on this computer:
plain `http://` is refused for any other host, since the password and the device token would
cross the network in the clear.

Signing in gives this computer its own device token, which it keeps in the system keychain
(macOS Keychain, Windows Credential Manager, the Secret Service on Linux), never in
`config.toml`. Without a working keychain the token lasts until RedShell quits. The token
shows under the account as *RedShell on* the computer's name and can be revoked there; a
revoked device is signed out at once. *Sign out* revokes the token on the server too, and says
so when the server could not be told.

A connected server has a section in the sidebar (the first server added turns it on; it is
`servers` in `appearance.sidebar_sections`) listing its sessions with what their agents are
doing: *needs approval*, *needs input*, *working*, *finished* or *exited*. "+" starts a session
from the server's profiles (its shells, agents and SSH hosts), and a session's menu opens,
renames or kills it. A session opens as a tab of its own, once in the whole app:

- Its screen comes from the server, so it looks the same on every device attached to it. The
  server sizes it: the device that typed last owns the size, so the terminal fits whoever is
  using it, and the others show it at that size.
- Closing the tab only detaches; the session keeps running on the server. *Kill* stops it, for
  every device.
- An agent's pending approval stands above its terminal with *Allow*, *Deny* and *Answer in
  terminal*, and a session in another tab that asks for an approval or for input raises a
  notice with *Open*. A server that cannot be reached shows above its tabs while RedShell
  reconnects; the tabs come back with their screens as soon as it is reachable again.
- Tabs of server sessions come back on the next start like any other (with
  `history.restore_tabs`) and attach to their session again; one whose session is gone closes
  and says so.

The connection is one WebSocket per server, which reconnects on its own with a growing, jittered
delay of up to ten seconds.

## SSH hosts

The hosts API reads and writes the server's `[[ssh.hosts]]` in `config.toml`, in place: comments
and the rest of the file stay as they are, and new sessions and `GET /api/profiles` use a change
at once. Each edit starts from the file as it is on disk, so changes you made to the file by
hand since the server started apply too; a file that does not load is never written. This is
how the desktop sends a host to the server: *Send to Server* in a host's menu sends it as the
desktop connects to it, without its identity file (a path on the desktop; the server connects
with its own keys), and asks before replacing a host of that name. `SshHost` has no field for a
secret, and a body with
any field it does not have is refused. A host is checked by the same rules as in the desktop's
host editor (`redshell_core::settings::ssh`): a unique name that does not start with `-`, an
address that does not start with `-` (or none when the name is a `~/.ssh/config` alias), a port
from 1 to 65535, no control characters, a startup command that does not start with `-` and
closes its quotes, and port forwards with their ports, a target unless they are SOCKS proxies,
plain addresses, and a listening port no other forward of the host takes. Saving a host that is
how the desktop sends a host to the server. `SshHost` has no field for a secret, and a body with
any field it does not have is refused. A host is checked as the desktop's host editor checks
it: a unique name that does not start with `-`, an address that does not start with `-` (or
none when the name is a `~/.ssh/config` alias), a port from 1 to 65535, names and addresses of
at most 255 characters, paths, arguments and the startup command of at most 4,096, and at most
64 entries in a list. The audit log keeps a saved host's extra arguments and startup command in
full. Saving a host that is
only in the server user's `~/.ssh/config` (`PUT` under its own name) writes an entry with the
fields that differ, which ssh layers over the file's own.

## Security model

- No default account and no default password; the first account comes from the setup link in
  the log, or from the `user` command.
- Passwords are Argon2id hashes and need at least 10 characters; nothing else is enforced.
  Sign-in has the same error, and takes the same time, for an unknown name and a wrong password.
  After 3 failures per client address (an IPv6 /64) and per name, each attempt waits 1 s, 2 s,
  4 s, … after the last failure, up to 15 minutes for an address and 2 minutes for a name. Anyone
  who knows a name can earn its backoff and lock its owner out, so that one stays short, while
  guesses spread over many addresses still meet it. Every attempt is in the audit log; throttled
  ones are logged at most once a minute. A name longer than 64 characters is refused before
  anything records it, and password checks (Argon2) run one at a time, sign-ins apart from
  signed-in users, with at most 16 waiting before more are answered `rate_limited`.
- A signed-in browser or device re-authenticates before a change that could hand the account
  to whoever holds a stolen or forgotten session: adding or removing a passkey, turning
  passkey-only on or off, approving a pairing, signing out another browser or device, and
  changing the password of a passkey-only account (others give the current password). Signing
  in with a password or passkey counts; `POST /api/auth/reauth` does it again. It holds for five
  minutes; otherwise these answer `reauth_required` (403). A paired device starts without one.
- Tokens are 256-bit random values. The database keeps only their SHA-256. Ids of accounts,
  browser sessions and devices are never used twice, and an open WebSocket stays only while its
  own token does. Device tokens do not expire: each shows when and from where it was last used,
  and can be revoked.
- Browsers get a `__Host-redshell-session` cookie (HttpOnly, Secure, SameSite=Strict) that
  lasts 30 days from its last use. Other clients get a named bearer device token. Both are
  listed under the account, a browser named after its User-Agent (`Safari on iPhone`), with
  when and from where it was last used (also refreshed hourly while a WebSocket stays open),
  and can be revoked; revoking one, signing out and changing the
  password (which signs out everything else) close its open WebSockets at once. Changes made
  with the `user` command, and a cookie that expires, close them within 30 seconds.
- A state-changing request and the WebSocket upgrade are refused when they carry an `Origin`
  other than our own: exactly `public_url` when it is `https`; otherwise `public_url`, or
  `https://<Host>` when there is none, and `http://<Host>` only for a loopback host on a server
  without TLS of its own. A cookie without any `Origin` is refused too. Clients that are not
  browsers send no `Origin` and use bearer tokens.
- Every state-changing `/api` request (any method but GET, HEAD and OPTIONS) carries the header
  `X-RedShell: 1`, from every client. A page of another site cannot add it without a CORS
  preflight, which the server never answers.
- Bodies are at most 16 KiB on endpoints that need no sign-in and 64 KiB on the others (1 MiB
  for agent hooks, whose token is checked before the body is read). A client gets 10 seconds
  for a request's headers, also between requests on a kept-alive connection, and 10 for a TLS
  handshake; at most 256 connections are open at once, WebSockets included. Built-in TLS offers
  HTTP/1.1 only, so these timeouts hold for every client.
- Every `/api` endpoint needs a sign-in except `/api/auth/info`, `/api/auth/sign-in`,
  `/api/auth/passkey/*`, `/api/setup`, and starting and polling a pairing request. Responses
  never include password or token hashes. The log carries no command lines of sessions (their
  record in the database does), and the audit log is pruned of entries older than 180 days at
  start and then daily, as entries are written.
- Every response carries `Content-Security-Policy` (below), `X-Frame-Options: DENY`,
  `Referrer-Policy: no-referrer` and `X-Content-Type-Options: nosniff`, plus HSTS for a year
  when clients reach the server over https (built-in TLS or an https `public_url`). HSTS leaves
  out `includeSubDomains`: the server's name is often one of many under a domain it does not
  own, such as a tailnet's, whose other hosts may still serve plain http:

  ```
  default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:;
  font-src 'self' data:; connect-src 'self'; worker-src 'self'; manifest-src 'self'; object-src 'none';
  base-uri 'none'; frame-ancestors 'none'; form-action 'self'
  ```

- Every user of a server is trusted with all of its sessions: there is no isolation between
  users. Sessions run as the server's user.

## Protocol

The wire types are in the `redshell-protocol` crate; its tests generate the TypeScript
definitions in `web/src/protocol/` (`index.ts` re-exports them with `PROTOCOL_VERSION`). JSON
uses `snake_case`, tagged unions carry a `type` field, times are Unix milliseconds. Errors are
an `ApiError` (`{code, message, retry_after_secs?}`) with a matching status.
`GET /api/auth/info` reports the server's `protocol_version`; it goes up when a change would
break an older client. Version 2 requires `X-RedShell: 1` on every state-changing request.

### REST

| Method and path | Body → response |
|---|---|
| `GET /api/auth/info` | → `ServerInfo` (version, protocol version, setup required, password minimum) |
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
snapshot), `snapshot` (a resync after the client fell behind), `resized`, `detached`,
`sessions` / `session_updated` / `session_removed`, `approvals` / `approval_requested` /
`approval_resolved` (with who answered: a device's name, a browser's name such as
`Safari on iPhone`, or `terminal`), `event`
(approval requested, needs input, finished, notification, bell, exited) and `error`.

On `attached` and `snapshot`, reset the terminal, size it to `snapshot.cols` × `snapshot.rows`
and write `snapshot.data`; then write each output frame as it comes. The server's terminal
answers the program's queries (device attributes, cursor position, colours), so a client must
not forward the replies its own terminal emulator generates while drawing.

The server pings every 30 seconds; a revoked credential's socket is closed with code 4001.

## Resource use

An idle server does no work: there are no timers while nothing happens, besides a WebSocket
ping every 30 seconds per connected client. Each session costs a PTY reader thread and a small
event thread, plus its scrollback. Output to a client is queued at most 32 chunks deep on each
side of the socket, and input waiting for a program that does not read it at most 4 MiB (more
is refused with an `error`). Measured on Linux x86_64 (release build): 8.8 MB resident at start, most of
it the binary's own pages, 11.5 MB with five idle shell sessions, and no CPU time at all over
15 idle seconds. Each password check briefly takes 19 MiB for Argon2, which goes back to the OS
afterwards.
