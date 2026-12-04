# RedShell Server and RedShell Remote (PWA): design

Status: accepted for 0.0.3.

## Why

The owner runs coding agents (Claude Code, Codex, OpenCode) in RedShell and wants to keep driving them while away from the desk. Today an agent lives in a desktop tab and dies with the desktop. The goal is a small always-on box (a Raspberry Pi) that runs the sessions. The desktop RedShell attaches to them like to any tab, and a phone installs a PWA that is at least as convenient as Claude Code's Remote Control (`/rc`) and OpenCode's web/mobile access. It has to be light (a Pi), properly secured (password and passkey-only sign-in) and beautiful.

## Goals

- `redshell-server`: a headless binary (Linux x86_64/aarch64, also macOS/Windows) that owns PTY sessions (shells, agents, SSH hosts). Sessions survive every client disconnect.
- The desktop RedShell connects to one or more servers: their sessions show in the sidebar and open as normal tabs. New sessions start on the server. SSH hosts can be sent from the desktop to the server.
- RedShell Remote, a PWA served by the server: a session inbox with live agent state, a mobile terminal with a composer and key bar, approvals of agent actions, push notifications, new sessions, SSH hosts, account and device management.
- Sign-in with username and password (Argon2id), passkeys (WebAuthn, discoverable credentials: iPhone, Android, Windows Hello, security keys), and an optional passkey-only mode per user that turns password sign-in off.
- Idle footprint on a Pi: one process, no runtime besides the binary, a few MB of RAM per idle session.

## Non-goals (0.0.3)

- A hosted relay. Reachability comes from the owner's network: Tailscale Serve (recommended), a Cloudflare named tunnel, or a reverse proxy with a real certificate.
- Multi-tenant isolation between users on one server. Every user of a server is trusted with its sessions; there is no per-user sandbox.
- A structured chat transcript built from agent log files (their schemas are undocumented and move every release). The terminal stays the source of truth; structure comes from hooks (approvals, finished, needs input).
- Native mobile apps.

## Anti-goals

- Exposing a shell to the internet with weak auth: no default password, no unauthenticated endpoints besides sign-in, the PWA shell and the manifest.
- A heavy server (Node, Python, Docker required).
- A PWA that is a desktop terminal squeezed into a phone.

## Approaches considered

1. **Terminal-first server with hook-based agent awareness (chosen).** The server owns PTYs, exactly like desktop tabs, and multiplexes them to any number of clients. Agents get structure through their own extension points: Claude Code HTTP hooks (PermissionRequest is held open until a client answers, Notification, Stop, UserPromptSubmit) passed with `claude --settings '<json>'` so the user's config is untouched. Codex gets its `notify` program, and any program gets OSC 9 / OSC 777 notifications and BEL. Works for every agent and TUI, and the desktop and phone see the same session.
2. **Structured agents over ACP / app-server protocols.** Best chat UI, but the sessions would no longer be the TUIs the desktop shows, Claude and Codex need extra adapters (Node), and arbitrary programs are left out.
3. **Tail agent transcript files for a chat view.** Undocumented, version-fragile formats. Rejected for 0.0.3; it can come later as an optional lens on top of approach 1.

## Architecture

```
crates/redshell-protocol   serde types shared by server, desktop and (via ts-rs) the PWA
crates/redshell-server     lib + bin: axum/tokio HTTP + WebSocket, SQLite store
crates/redshell-app        desktop: src/remote/ (server list, auth, attach, host push)
web/                       PWA: Vite + React + TypeScript, xterm.js, TanStack Query, Zustand
```

### Server

- **Config.** The server reads the same `config.toml` format as the desktop, through `redshell-core::Settings` and `SettingsFile`, from its own config dir (`--config`). It adds a `[server]` section:
  - `listen` (default `127.0.0.1:4747`);
  - `public_url` (the HTTPS origin; required for passkeys and push);
  - `tls_cert` / `tls_key` (optional built-in TLS);
  - `trusted_proxies`.
  SSH hosts, agent and terminal settings mean the same thing as on the desktop.
- **Store.** SQLite (`rusqlite`, already used): users, password hashes, passkeys, browser sessions and device tokens (stored as SHA-256 of 256-bit random tokens), push subscriptions, VAPID keys, audit log, sessions metadata. WebAuthn ceremonies and pairing requests in flight live only in memory: they last minutes.
- **Sessions.** Each session is a `redshell-terminal` engine (alacritty VT + portable-pty) on the server.
  - A late client gets a snapshot and then the live stream. The snapshot is the screen and recent scrollback serialized as ANSI, plus the terminal modes a client needs to send the right input and draw the right screen: alt screen, application cursor and keypad, bracketed paste, mouse reporting and its encoding, focus reporting, cursor visibility and shape, and the title.
  - Size follows the client that last typed (like tmux `window-size latest`).
  - Sessions are listed with title, cwd, kind (shell, agent, ssh), exit state and agent state (`working`, `needs_approval`, `needs_input`, `idle`, `finished`), plus the last line of output.
- **API.** REST under `/api/*` (JSON) for auth, sessions, hosts, profiles, devices, passkeys, push, and server info. One WebSocket per client (`/api/ws`): JSON control messages plus binary frames for PTY data, per attached session.
- **Agent hooks.**
  - Hooks have their own listener, bound to loopback on a random port and never served on the public listener. A reverse proxy (Tailscale Serve, cloudflared) makes every request look like it came from loopback, so a loopback peer is never trusted by itself; every hook URL carries a per-session random token.
  - Claude Code agents are started with `--settings <file>`, a 0600 file in the server's runtime dir (inline JSON would show the token in `ps`). The file adds `http` hooks to `http://127.0.0.1:<hook port>/claude/<session>/<token>`.
  - PermissionRequest is held open, shown to every client of that session and to push, and answered by the first client that decides (allow, deny, or "answer in terminal", which returns no decision so Claude shows its own dialog).
  - The hook times out after `server.approval_timeout_secs` (default 600) with no decision.
  - The desktop shows the same approval as a banner over the tab, so a user at the desk is never left watching a held prompt.
  - Codex gets `-c notify=[...]` pointing at `redshell-server hook codex`.
  - OSC 9 / 777 / BEL from any session raise a notification event.
- **Push.** Web Push with VAPID (keys generated at first start), RFC 8291 encryption in pure Rust (no OpenSSL, so it cross-compiles for the Pi). Sent for approval needed, input needed, finished and failed exit, but not while a client is actively typing in that session.
- **Plain HTTP.** It is allowed only on a loopback listener (behind Tailscale Serve or another TLS proxy). A non-loopback `listen` without `tls_cert`/`tls_key` is refused at start. The desktop client refuses `http://` server URLs that are not loopback, because a bearer token would cross the network in clear.
- **Static PWA.** Built assets are embedded in the binary. Strict CSP, no inline script, `X-Frame-Options: DENY`, `Referrer-Policy: no-referrer`.

### Auth

- **First start.** It prints a one-time setup link (`<public_url>/setup?code=…`, valid 30 minutes) to the log, and the first account is created there. CLI subcommands are `redshell-server user add|passwd|remove|reset-passkeys` and `redshell-server serve`.
- **Passwords.** Argon2id. Sign-in is rate-limited per IP and per user (exponential backoff), with the same error for an unknown user and a wrong password, and the attempt is logged.
- **Passkeys.** `webauthn-rs`: discoverable credentials, so "Sign in with a passkey" works without typing a name. Several passkeys per user, each with a name and a last-used time, and each can be revoked. Passkey-only mode refuses password sign-in for that user; it can be switched on only while the user has a passkey.
- **Browser sessions.** A `__Host-` cookie, HttpOnly, Secure, SameSite=Strict, with a 30-day sliding expiry. Every state-changing request needs a matching Origin (exactly `public_url` when it is https) and the header `X-RedShell: 1`, and the WebSocket upgrade is checked against `public_url`.
- **Desktop devices.** Bearer device tokens. The desktop gets one either by username and password in its dialog, or by browser pairing:
  1. the desktop asks for a pairing request and shows its short code (for example `KX7-4MP`), then opens `<public_url>/pair`;
  2. the user signs in there, including by passkey, and types the code shown on the desktop. The page then shows the device name and asks to approve it. A link that pre-fills the code is never offered, so a pairing request someone else started cannot be approved by clicking a link;
  3. the desktop polls and receives the token. A request expires after 10 minutes.
  Devices are listed and can be revoked from the PWA and the desktop.

### Desktop client

- Settings has a Servers page: add a server (URL), sign in (password or browser pairing), sign out, and remove.
- The sidebar gets a `servers` section listing each server's sessions with their agent state, plus a "+" for a new session on that server.
- A remote session opens as a tab through `Terminal::external` over the WebSocket. Tabs of remote sessions are restored on start.
- On an SSH host's context menu, "Send to server…" copies the host. Secrets never leave the machine.

### PWA

The visual contract is [remote-pwa-visual.md](remote-pwa-visual.md). A design review checks it on real mobile screenshots before release.

**Screens:**
- sign-in (passkey first, password second), plus first-run setup;
- session inbox (cards with live state; those needing attention first);
- session view: full-bleed xterm.js; a key bar with Esc, Tab, Ctrl, arrows, ↑↓ history and paste; a composer that sends a line; an approval bottom sheet with the tool, command or diff and the actions Allow, Always allow, Deny, and Answer in terminal;
- new session (agent, shell or SSH host; folder from recent folders);
- SSH hosts;
- settings: passkeys, devices, notifications, password, passkey-only.

**Behaviour:**
- installable (manifest and icons), with a service worker for the app shell and push;
- reconnects transparently;
- works on iPhone Safari, Android Chrome and desktop browsers.

## Security notes

- The server never stores a secret in plain text that a client gave it, except the PTY data it must show.
- Hooks run on loopback with a per-session random token.
- Every endpoint except `/`, static assets, the manifest, `/api/auth/*` and `/api/setup` requires a valid session or device token.
- Responses never include password hashes, token hashes or WebAuthn private material.

## Packaging

- The release gets `redshell-server` for linux-x86_64 and linux-aarch64 (Raspberry Pi OS 64-bit) as a tarball and a `.deb` with a systemd unit (`redshell-server.service`, a dedicated user, state in `/var/lib/redshell-server`).
- The PWA is built in CI (`npm ci && npm run build`) before cargo.
- Without a built PWA, `cargo build` embeds a small page that says how to build it.

## Left to the builders

Exact endpoint paths and message names are left to the builders and documented in `docs/REMOTE.md`. So are the internal module split, the snapshot format details, the backoff constants and the component structure of the PWA.
