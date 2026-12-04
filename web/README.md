# RedShell Remote

The web app that `redshell-server` serves, a PWA you install on a phone's home screen: the inbox
of sessions, terminals, approvals and settings. The server embeds `web/dist` when it is built
(see [docs/REMOTE.md](../docs/REMOTE.md#from-source)); the design is in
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
the sheet, adding a passkey right after signing in (which counts as a re-authentication) and
signing in with it from the button and from autofill (Chromium's virtual authenticator), pairing
a device by its code (the device side with curl) under the page's warning, and an SSH host with a
port forward written to the server's `config.toml`. Before approving the pairing and before
signing out another browser, the test lets the last re-authentication lapse (it clears it in the
server's database), so "Confirm it's you" asks first: for the passkey, then for the password. The
agent is a fake `claude` put first on the server's `PATH`, so no real agent runs. Every process it started is stopped and its folder
removed, also when a step fails.

It needs cargo, curl, `playwright-core` and a Chromium at `/usr/bin/chromium` (`CHROMIUM=` to
use another), and is not part of `npm test`. `npm run e2e -- --no-build` skips the builds, and
`--shots <dir>` saves screenshots of the real screens.

## Mock mode

Without a server, add `?mock` to any URL of the dev server: a mock backend in the browser speaks
the same REST and WebSocket protocol, with live agents, approvals and shells that echo. It stays
on for the tab until the tab is closed. `npm run build:mock` writes a build into `dist-mock/` that
always runs on the mock. The production build (`npm run build`, what the server embeds) has no
mock at all: the chunk isn't emitted and `?mock` does nothing, so no link can dress a real
server's address in a fake app. `?mock=<scenario>` starts from a particular state:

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
| `diff`, `write`, `other`, `expiring` | An edit, a new file, a web fetch, and a request about to time out |
| `answer-fails`, `remote-answer` | Answers that fail to send, or come from another device |

In mock mode, /pair knows one code: `KX7-4MP`, from another network than the browser's. A
signed-in scenario starts without a recent re-authentication, so adding or removing a passkey,
passkey-only, approving a pairing and revoking a device ask "Confirm it's you" first (any
password of 10 characters or more, or the passkey sheet) until the next five minutes are up.

## Icons and screenshots

`npm run icons` renders the app icons, the maskable icon, the notification badge and the iOS
splash screens from the repository's `assets/icon/*.svg` into `public/`, and writes the splash `<link>` tags
into `index.html`.

`npm run screenshots` builds the mock build, serves it with `vite preview` on a free port for the
run, and saves every screen and state in Chromium at 390×844, 844×390 (the approval sheet in
landscape) and 1280×800, light and dark, into `shots/` at 2x (`--scale`). `--only name,name`
picks shots by prefix, `--no-build` reuses `dist-mock/`, and `--url` shoots a server that is
already running, such as the dev server. It needs `playwright-core` and a Chromium at
`/usr/bin/chromium`.
