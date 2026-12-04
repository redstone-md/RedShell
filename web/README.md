# RedShell Remote

The PWA that `redshell-server` serves: the inbox of sessions, terminals, approvals and settings
on a phone or in a browser. The server embeds `web/dist` when it is built (see
[docs/REMOTE.md](../docs/REMOTE.md)); the design is in
[docs/design/remote-pwa-visual.md](../docs/design/remote-pwa-visual.md).

## Development

```sh
npm ci
npm run dev        # http://localhost:5173, /api proxied to a server on 127.0.0.1:4747
```

`npm run typecheck`, `npm run lint` and `npm run test` check the code, and `npm run build`
writes `dist/` for the server to embed.

The types in `src/protocol/` are generated from `redshell-protocol` by ts-rs (`cargo test -p
redshell-protocol`); don't edit them. Every call the app makes to the server is in
`src/api/client.ts`.

## End-to-end test

`npm run e2e` runs the app against a real `redshell-server` in Chromium. It builds the PWA and
the server that embeds it, starts the server on a free port with a throwaway config directory and
home under the system temp folder, and walks through: password sign-in, a shell session that
runs what the composer sends, renaming and ending it, an agent's permission request allowed from
the sheet, adding a passkey and signing in with it from the button and from autofill (Chromium's
virtual authenticator), pairing a device by its code (the device side with curl), and an SSH host
with a port forward written to the server's `config.toml`. The agent is a fake `claude` put first
on the server's `PATH`, so no real agent runs. Every process it started is stopped and its folder
removed, also when a step fails.

It needs cargo, curl, `playwright-core` and a Chromium at `/usr/bin/chromium` (`CHROMIUM=` to
use another), and is not part of `npm test`. `npm run e2e -- --no-build` skips the builds, and
`--shots <dir>` saves screenshots of the real screens.

## Mock mode

Without a server, add `?mock` to any URL (or run with `VITE_MOCK=1`): a mock backend in the
browser speaks the same REST and WebSocket protocol, with live agents, approvals and shells
that echo. It stays on for the tab until the tab is closed. `?mock=<scenario>` starts from a
particular state:

| Scenario | Shows |
| --- | --- |
| `empty` | No sessions yet |
| `loading`, `error` | The session list loading forever, or failing |
| `signed-out`, `rate-limited`, `unreachable` | Sign-in, its backoff, and a server that is down |
| `setup`, `setup-expired` | First-run setup, and a setup code that is used up |
| `no-passkeys`, `passkey-only` | Accounts without passkeys, or with password sign-in off |
| `passkeys-off` | A server without an https `public_url`, so without passkeys (signed out) |
| `push-on` | This browser subscribed to notifications, with its event switches |
| `reconnecting`, `arrival` | A dropped WebSocket, and a banner from another session |
| `diff`, `other`, `expiring` | An edit, a web fetch, and a request about to time out |
| `answer-fails`, `remote-answer` | Answers that fail to send, or come from another device |

In mock mode, /pair knows one code: `KX7-4MP`.

## Icons and screenshots

`npm run icons` renders the app icons, the maskable icon, the notification badge and the iOS
splash screens from `assets/icon/*.svg` into `public/`, and writes the splash `<link>` tags
into `index.html`.

`npm run screenshots` drives a production preview (`npm run build && npx vite preview --port
4173`) in Chromium at 390×844 and 1280×800 and saves every screen and state, light and dark,
into `shots/`. It needs `playwright-core` and a Chromium at `/usr/bin/chromium`.
