// An in-browser fake of redshell-server, for developing and screenshotting every screen
// without one. It speaks the same REST and WebSocket protocol as the real server, so the
// whole client layer (HTTP, framing, reconnects) runs for real against it.
//
// Scenarios (`?mock=<name>`): default, empty, loading, error, signed-out, rate-limited,
// unreachable, setup, setup-expired, reconnecting, diff, write, other, expiring, answer-fails,
// remote-answer, arrival, no-passkeys, passkey-only, passkeys-off, push-on.
//
// A signed-in scenario starts without a recent re-authentication, as after a sign-in long ago:
// the changes that need one answer `reauth_required` until "Confirm it's you" (any password of
// 10 characters or more, or the passkey sheet) or a sign-in.

import { PROTOCOL_VERSION } from "../../protocol/index.ts";
import type { Transport } from "../client";
import { MOCK_ENDPOINT, mockWebAuthn, mockWebPush } from "./platform";
import { MockSocket, type SocketHost } from "./socket";
import type {
  Account,
  Approval,
  ApprovalAnswer,
  ApprovalDecision,
  ApiError,
  ClientMessage,
  Modes,
  PairingInfo,
  PasskeyChallenge,
  PushEvent,
  PushSubscriptionInfo,
  ServerInfo,
  ServerMessage,
  SessionInfo,
  SshHost,
  User,
} from "../types";
import * as data from "./data";
import { asked, claudeScreen, dim, render, result, said, type Screen, shellScreen, tool } from "./screens";

const LATENCY_MS = 140;
const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

const USER: User = { id: 1, username: "andy", created_at: Date.parse("2026-03-03T10:00:00Z") };

const MODES: Modes = {
  alt_screen: false,
  app_cursor: false,
  app_keypad: false,
  bracketed_paste: true,
  mouse_tracking: null,
  mouse_encoding: "normal",
  focus_reporting: false,
  cursor_visible: true,
  cursor_shape: "block",
  cursor_blinking: false,
  title: null,
};

const WORK = [
  "Read src/lib/feed.ts",
  "Edit src/routes/+page.svelte",
  "Bash npm run check",
  "Read src/lib/components/ReleaseList.svelte",
  "Edit src/lib/components/ReleaseList.svelte",
  "Bash npm run test -- --run",
];

type Reply = { status: number; body?: unknown } | "hang";

const ok = (body?: unknown): Reply => ({ status: body === undefined ? 204 : 200, body });
const fail = (status: number, code: ApiError["code"], message: string, extra: Partial<ApiError> = {}): Reply => ({
  status,
  body: { code, message, ...extra } satisfies ApiError,
});

function field(body: unknown, key: string): unknown {
  return typeof body === "object" && body !== null && key in body ? (body as Record<string, unknown>)[key] : undefined;
}
const text = (body: unknown, key: string) => {
  const value = field(body, key);
  return typeof value === "string" ? value : "";
};

/** Enough of a check for the mock: the real server validates every field. */
function isSshHost(body: unknown): body is SshHost {
  return typeof field(body, "name") === "string";
}

/** The one pairing code the mock knows, typed as `KX7-4MP`. */
const PAIRING_CODE = "KX74MP";

const PUSH_EVENTS: readonly PushEvent[] = ["approval_requested", "needs_input", "finished", "failed", "notification"];

/** How long a re-authentication holds, as on the server. */
const REAUTH_MS = 5 * 60_000;

const REAUTH_REQUIRED = fail(403, "reauth_required", "Confirm it's you before this change.");

class MockBackend implements SocketHost {
  private readonly scenario: string;
  private signedIn: boolean;
  private passkeyOnly: boolean;
  /** Until when the last re-authentication holds. */
  private reauthUntil: number | null = null;
  private readonly sessions: Map<string, SessionInfo>;
  private readonly screens: Map<string, Screen>;
  private approvals: Approval[];
  private passkeys;
  private devices;
  private browsers;
  private hosts: SshHost[] = [...data.hosts];
  private pushSubscriptions: PushSubscriptionInfo[];
  private readonly sockets = new Set<MockSocket>();
  private nextChannel = 1;
  private nextId = 1;
  private socketsOpened = 0;
  /** `loading` and `error` show the REST states, so the socket must not deliver the list. */
  private refuseSockets: boolean;
  private workStep = 0;

  constructor(scenario: string) {
    const now = Date.now();
    const seed = data.seed(scenario, now);
    this.scenario = scenario;
    this.signedIn = !["signed-out", "rate-limited", "unreachable", "setup", "setup-expired", "passkeys-off"].includes(scenario);
    this.passkeyOnly = scenario === "passkey-only";
    this.refuseSockets = scenario === "loading" || scenario === "error";
    this.sessions = new Map(seed.sessions.map((s) => [s.id, s]));
    this.screens = seed.screens;
    this.approvals = seed.approvals;
    this.passkeys = data.passkeys(now, scenario);
    this.devices = data.devices(now);
    this.browsers = data.browsers(now);
    this.pushSubscriptions = data.pushSubscriptions(now, scenario === "push-on" ? MOCK_ENDPOINT : null);
    setInterval(() => {
      this.work();
    }, 2600);
  }

  connect(): MockSocket {
    this.socketsOpened += 1;
    const socket = new MockSocket(this, this.refuseSockets || !this.signedIn);
    this.sockets.add(socket);
    return socket;
  }

  disconnect(socket: MockSocket): void {
    this.sockets.delete(socket);
  }

  async fetch(input: string, init: RequestInit): Promise<Response> {
    if (this.scenario === "unreachable") {
      await delay(400);
      throw new TypeError("Failed to fetch");
    }
    await delay(LATENCY_MS);
    const url = new URL(input, location.origin);
    const body: unknown = typeof init.body === "string" ? JSON.parse(init.body) : null;
    const reply = this.route(init.method ?? "GET", url.pathname, url.searchParams, body);
    if (reply === "hang") return new Promise<Response>(() => undefined);
    const payload = reply.body === undefined ? null : JSON.stringify(reply.body);
    return new Response(payload, { status: reply.status, headers: { "Content-Type": "application/json" } });
  }

  // REST

  private route(method: string, path: string, query: URLSearchParams, body: unknown): Reply {
    const key = `${method} ${path}`;
    const open = this.publicRoute(key, body);
    if (open) return open;
    if (!this.signedIn) return fail(401, "unauthorized", "Sign in first.");
    return this.accountRoute(key, path, method, body) ?? this.sessionRoute(key, path, method, query, body) ?? fail(404, "not_found", `No route for ${key}`);
  }

  private publicRoute(key: string, body: unknown): Reply | null {
    switch (key) {
      case "GET /api/auth/info":
        return ok({
          version: "0.0.3",
          protocol_version: PROTOCOL_VERSION,
          setup_required: this.scenario === "setup",
          min_password_length: 10,
          passkeys: this.passkeysAvailable,
        } satisfies ServerInfo);
      case "GET /api/auth/me":
        return this.signedIn ? ok(USER) : fail(401, "unauthorized", "Sign in first.");
      case "POST /api/auth/sign-in":
        if (this.scenario === "rate-limited") {
          return fail(429, "rate_limited", "Too many attempts.", { retry_after_secs: 42 });
        }
        if (text(body, "username") !== USER.username || text(body, "password").length < 10) {
          return fail(401, "invalid_credentials", "Wrong username or password.");
        }
        if (this.passkeyOnly) return fail(403, "passkey_required", "This account signs in with a passkey.");
        return this.signIn();
      case "POST /api/setup":
        if (text(body, "code") === "expired") return fail(403, "forbidden", "This setup link has expired.");
        return this.signIn();
      case "POST /api/auth/passkey/begin":
        if (!this.passkeysAvailable) return fail(503, "unavailable", "Passkeys need an https public_url.");
        return ok({
          ceremony: "mock-sign-in",
          options: { publicKey: { challenge: "bW9jay1jaGFsbGVuZ2U", rpId: location.hostname, timeout: 60_000, userVerification: "required" } },
        } satisfies PasskeyChallenge);
      case "POST /api/auth/passkey/finish":
        return this.signIn();
      default:
        return null;
    }
  }

  private get passkeysAvailable(): boolean {
    return this.scenario !== "passkeys-off";
  }

  private account(): Account {
    return {
      ...USER,
      passkey_only: this.passkeyOnly,
      passkeys: this.passkeys.length,
      passkeys_available: this.passkeysAvailable,
      reauth_expires_at: this.reauthHolds ? (this.reauthUntil ?? undefined) : undefined,
    };
  }

  private get reauthHolds(): boolean {
    return (this.reauthUntil ?? 0) > Date.now();
  }

  /** A sign-in or "Confirm it's you": changes that need a re-authentication go through for a while. */
  private reauthenticated(): number {
    this.reauthUntil = Date.now() + REAUTH_MS;
    return this.reauthUntil;
  }

  private signIn(): Reply {
    this.signedIn = true;
    this.reauthenticated();
    return ok({ user: USER, device_token: null });
  }

  /** `POST /api/auth/reauth`: the password unless passkey-only, or the mock passkey sheet's answer. */
  private reauth(body: unknown): Reply {
    if (text(body, "method") === "passkey") {
      if (text(body, "ceremony") !== "mock-reauth") return fail(401, "invalid_credentials", "That passkey was not accepted.");
    } else if (this.passkeyOnly) {
      return fail(403, "passkey_required", "This account signs in with a passkey.");
    } else if (text(body, "password").length < 10 || text(body, "password") === "wrong-password") {
      return fail(401, "invalid_credentials", "Wrong password.");
    }
    return ok({ reauth_expires_at: this.reauthenticated() });
  }

  /** Turning passkey-only on signs out the other sign-ins, all of which the mock takes for password ones. */
  private setPasskeyOnly(enabled: boolean): Reply {
    if (enabled && this.passkeys.length === 0) return fail(409, "conflict", "Add a passkey first.");
    this.passkeyOnly = enabled;
    if (enabled) {
      this.devices = this.devices.filter((d) => d.current);
      this.browsers = this.browsers.filter((b) => b.current);
    }
    return ok(this.account());
  }

  private accountRoute(key: string, path: string, method: string, body: unknown): Reply | null {
    switch (key) {
      case "POST /api/auth/sign-out":
        this.signedIn = false;
        for (const socket of this.sockets) socket.close(4001);
        return ok({});
      case "POST /api/auth/reauth":
        return this.reauth(body);
      case "POST /api/auth/reauth/passkey/begin":
        if (!this.passkeysAvailable) return fail(503, "unavailable", "Passkeys need an https public_url.");
        if (this.passkeys.length === 0) return fail(409, "conflict", "This account has no passkey; use the password.");
        return ok({
          ceremony: "mock-reauth",
          options: { publicKey: { challenge: "bW9jay1yZWF1dGg", rpId: location.hostname, timeout: 60_000, userVerification: "required" } },
        } satisfies PasskeyChallenge);
      case "GET /api/account":
        return ok(this.account());
      case "POST /api/account/password":
        if (this.passkeyOnly && !this.reauthHolds) return REAUTH_REQUIRED;
        return text(body, "current_password") === "wrong-password"
          ? fail(401, "invalid_credentials", "Wrong password.")
          : ok({});
      case "PUT /api/account/passkey-only":
        return this.reauthHolds ? this.setPasskeyOnly(field(body, "enabled") === true) : REAUTH_REQUIRED;
      case "GET /api/account/passkeys":
        return ok(this.passkeys);
      case "POST /api/account/passkeys/begin":
        if (!this.reauthHolds) return REAUTH_REQUIRED;
        return ok({
          ceremony: "mock-register",
          options: {
            publicKey: {
              challenge: "bW9jay1yZWdpc3Rlcg",
              rp: { name: "RedShell", id: location.hostname },
              user: { id: "dXNlci0x", name: USER.username, displayName: USER.username },
              pubKeyCredParams: [{ type: "public-key", alg: -7 }],
              authenticatorSelection: { residentKey: "required", requireResidentKey: true, userVerification: "required" },
            },
          },
        } satisfies PasskeyChallenge);
      case "POST /api/account/passkeys/finish": {
        const passkey = { id: Date.now(), name: text(body, "name") || "Passkey", created_at: Date.now(), last_used_at: null };
        this.passkeys = [...this.passkeys, passkey];
        return ok(passkey);
      }
      case "GET /api/account/devices":
        return ok(this.devices);
      case "GET /api/account/sessions":
        return ok(this.browsers);
      default:
        break;
    }

    const passkey = /^\/api\/account\/passkeys\/(\d+)$/.exec(path);
    if (passkey) {
      const id = Number(passkey[1]);
      if (method === "DELETE") {
        if (!this.reauthHolds) return REAUTH_REQUIRED;
        if (this.passkeyOnly && this.passkeys.length === 1) {
          return fail(409, "conflict", "Turn off passkey-only sign-in before removing your last passkey.");
        }
        this.passkeys = this.passkeys.filter((p) => p.id !== id);
        return ok();
      }
      this.passkeys = this.passkeys.map((p) => (p.id === id ? { ...p, name: text(body, "name") } : p));
      return ok(this.passkeys.find((p) => p.id === id));
    }
    const device = /^\/api\/account\/(devices|sessions)\/(\d+)$/.exec(path);
    if (device && method === "DELETE") {
      if (!this.reauthHolds) return REAUTH_REQUIRED;
      const id = Number(device[2]);
      if (device[1] === "devices") this.devices = this.devices.filter((d) => d.id !== id);
      else this.browsers = this.browsers.filter((b) => b.id !== id);
      return ok();
    }
    const pairing = /^\/api\/pair\/([^/]+)(\/approve|\/reject)?$/.exec(path);
    if (pairing) {
      const code = decodeURIComponent(pairing[1] ?? "").replace("-", "").toUpperCase();
      if (code !== PAIRING_CODE) return fail(404, "not_found", "No such pairing request.");
      if (pairing[2] === "/approve" && !this.reauthHolds) return REAUTH_REQUIRED;
      const now = Date.now();
      return ok({
        code: "KX7-4MP",
        device_name: "MacBook Pro",
        platform: "macOS",
        ip: "100.64.0.2",
        // Another network than this browser's, so the page shows its warning.
        same_address: false,
        created_at: now - 2 * 60_000,
        expires_at: now + 8 * 60_000,
      } satisfies PairingInfo);
    }
    return null;
  }

  private sessionRoute(key: string, path: string, method: string, query: URLSearchParams, body: unknown): Reply | null {
    switch (key) {
      case "GET /api/sessions":
        if (this.scenario === "loading") return "hang";
        if (this.scenario === "error") return fail(500, "internal", "The session store is unavailable.");
        return ok([...this.sessions.values()]);
      case "POST /api/sessions":
        return this.create(text(body, "profile"), text(body, "cwd"));
      case "GET /api/approvals":
        return ok(this.approvals);
      case "GET /api/profiles":
        return ok(data.profiles);
      case "GET /api/fs/folders": {
        // Like the server: `~` is the home, and the listing names the folder as it was asked for.
        const path = query.get("path") ?? "";
        const folder = data.folder(path);
        if (!folder.startsWith("/")) return fail(400, "bad_request", "the folder must be an absolute path");
        const folders = data.folderTree[folder];
        return folders ? ok({ path, folders, truncated: false }) : fail(403, "forbidden", `${folder}: No such file or directory`);
      }
      case "GET /api/push/key":
        return ok({ vapid_public_key: "BEl62iUYgUivxIkv69yViEuiBIa-Ib9-SkvMeAtA3LFgDzkrxZJjSgSnfckjBJuBkr3qBUYIHBQFLXYp5Nksh8U" });
      case "GET /api/hosts":
        return ok(this.hosts);
      case "POST /api/hosts":
        return this.saveHost(body, null);
      case "GET /api/push/subscriptions":
        return ok(this.pushSubscriptions);
      case "POST /api/push/subscriptions": {
        const subscription = { endpoint: text(body, "endpoint"), events: [...PUSH_EVENTS], created_at: Date.now(), current: true };
        this.pushSubscriptions = [...this.pushSubscriptions.filter((sub) => !sub.current), subscription];
        return ok({});
      }
      case "PUT /api/push/subscriptions": {
        const events = field(body, "events");
        const chosen = PUSH_EVENTS.filter((event) => Array.isArray(events) && events.includes(event));
        this.pushSubscriptions = this.pushSubscriptions.map((sub) =>
          sub.endpoint === text(body, "endpoint") ? { ...sub, events: chosen } : sub,
        );
        return ok({});
      }
      case "DELETE /api/push/subscriptions":
        this.pushSubscriptions = this.pushSubscriptions.filter((sub) => sub.endpoint !== text(body, "endpoint"));
        return ok({});
      case "POST /api/push/test":
        return ok({});
      default:
        break;
    }

    const session = /^\/api\/sessions\/([^/]+)$/.exec(path);
    if (session) {
      const id = decodeURIComponent(session[1] ?? "");
      if (method === "DELETE") {
        this.kill(id);
        return ok();
      }
      const name = field(body, "name");
      this.update(id, { name: typeof name === "string" && name ? name : null });
      return ok(this.sessions.get(id));
    }
    const approval = /^\/api\/approvals\/([^/]+)$/.exec(path);
    if (approval) {
      if (this.scenario === "answer-fails") return fail(502, "internal", "Bad gateway");
      const decision = text(body, "decision");
      if (decision !== "allow" && decision !== "allow_always" && decision !== "deny" && decision !== "terminal") {
        return fail(400, "bad_request", "Unknown decision.");
      }
      this.answer(decodeURIComponent(approval[1] ?? ""), { decision }, "browser");
      return ok({});
    }
    const host = /^\/api\/hosts\/([^/]+)$/.exec(path);
    if (host) {
      const name = decodeURIComponent(host[1] ?? "");
      if (method === "DELETE") {
        this.hosts = this.hosts.filter((h) => h.name !== name);
        return ok();
      }
      return this.saveHost(body, name);
    }
    return null;
  }

  private saveHost(body: unknown, previous: string | null): Reply {
    if (!isSshHost(body) || !body.name) return fail(400, "bad_request", "A host needs a name.");
    const saved: SshHost = { ...body, origin: "redshell" };
    this.hosts = [...this.hosts.filter((h) => h.name !== previous && h.name !== saved.name), saved];
    return ok(saved);
  }

  // Sessions

  private create(profileId: string, cwd: string): Reply {
    const profile = data.profiles.find((p) => p.id === profileId);
    if (!profile) return fail(400, "bad_request", "Unknown profile.");
    if (!profile.available) {
      return fail(400, "bad_request", `\`${profile.description}\` was not found on the server.`);
    }
    const folder = cwd ? data.folder(cwd) : data.HOME;
    if (profile.kind !== "ssh" && !data.folderTree[folder]) return fail(400, "bad_request", `${folder} is not a folder`);
    const id = `s${this.nextId++}`;
    const now = Date.now();
    const isAgent = profile.kind === "agent";
    const info: SessionInfo = {
      id,
      name: null,
      title: profile.kind === "ssh" ? profile.name : (folder.split("/").pop() ?? folder),
      kind: profile.kind,
      profile: profile.id,
      profile_name: profile.name,
      command: null,
      start_cwd: profile.kind === "ssh" ? null : folder,
      agent: isAgent ? profile.id.replace("agent:", "") : null,
      agent_state: isAgent ? "idle" : null,
      last_message: null,
      cwd: profile.kind === "ssh" ? null : folder,
      cols: 47,
      rows: 39,
      created_at: now,
      active_at: now,
      last_line: null,
      exit: null,
      pending_approvals: 0,
    };
    this.sessions.set(id, info);
    const [user, address] = profile.kind === "ssh" ? profile.description.split("@") : ["andy", "pi"];
    this.screens.set(id, isAgent ? claudeScreen([]) : shellScreen(user ?? "andy", profile.kind === "ssh" ? profile.name : (address ?? "pi"), profile.kind === "ssh" ? "~" : folder.replace(data.HOME, "~"), []));
    this.broadcast({ type: "session_updated", session: info });
    return ok(info);
  }

  private update(id: string, fields: Partial<SessionInfo>): void {
    const current = this.sessions.get(id);
    if (!current) return;
    const next = { ...current, ...fields };
    this.sessions.set(id, next);
    this.broadcast({ type: "session_updated", session: next });
  }

  private kill(id: string): void {
    this.sessions.delete(id);
    this.approvals = this.approvals.filter((a) => a.session !== id);
    for (const socket of this.sockets) {
      for (const [channel, session] of socket.channels) {
        if (session === id) {
          socket.channels.delete(channel);
          socket.deliver({ type: "detached", channel });
        }
      }
    }
    this.broadcast({ type: "session_removed", id });
  }

  private answer(id: string, answer: ApprovalAnswer, by: string | null): void {
    const approval = this.approvals.find((a) => a.id === id);
    if (!approval) return;
    this.approvals = this.approvals.filter((a) => a.id !== id);
    const outcomes = { allow: "allowed", allow_always: "allowed", deny: "denied", terminal: "terminal" } as const satisfies Record<
      ApprovalDecision,
      string
    >;
    this.broadcast({ type: "approval_resolved", id, session: approval.session, outcome: outcomes[answer.decision], answered_by: by });
    const remaining = this.approvals.filter((a) => a.session === approval.session).length;
    const screen = this.screens.get(approval.session);
    const allowed = answer.decision === "allow" || answer.decision === "allow_always";
    if (screen?.kind === "agent" && answer.decision !== "terminal") {
      screen.transcript.splice(-1, 1, ...result(allowed ? "Done" : dim("Denied by user")));
      if (allowed) screen.transcript.push("", said("Running the tests again."));
      this.redraw(approval.session);
    }
    this.update(approval.session, {
      pending_approvals: remaining,
      agent_state: remaining > 0 ? "needs_approval" : "working",
      active_at: Date.now(),
      last_line: allowed ? "Running the tests again." : "Denied by user",
    });
  }

  private request(approval: Approval): void {
    this.approvals = [...this.approvals, approval];
    this.broadcast({ type: "approval_requested", approval });
    this.broadcast({
      type: "event",
      event: { session: approval.session, kind: "approval_requested", title: null, body: approval.summary, at: Date.now() },
    });
    const session = this.sessions.get(approval.session);
    if (session) {
      this.update(session.id, {
        agent_state: "needs_approval",
        pending_approvals: session.pending_approvals + 1,
        active_at: Date.now(),
      });
    }
  }

  /** Moves every working agent one step along, like an agent reading and editing files. */
  private work(): void {
    for (const session of this.sessions.values()) {
      const screen = this.screens.get(session.id);
      if (session.agent_state !== "working" || screen?.kind !== "agent") continue;
      const step = WORK[this.workStep % WORK.length] ?? "";
      const [verb = "", ...rest] = step.split(" ");
      screen.transcript.push(tool(verb, rest.join(" ")));
      if (screen.transcript.length > 60) screen.transcript.splice(3, 2);
      this.redraw(session.id);
      this.update(session.id, { last_line: step, active_at: Date.now() });
    }
    this.workStep += 1;
  }

  // WebSocket

  receive(socket: MockSocket, message: ClientMessage): void {
    switch (message.type) {
      case "subscribe":
        this.subscribed(socket);
        break;
      case "attach": {
        const session = this.sessions.get(message.session);
        const screen = this.screens.get(message.session);
        if (!session || !screen) {
          socket.deliver({ type: "error", code: "not_found", message: "No such session." });
          return;
        }
        const channel = this.nextChannel++;
        socket.channels.set(channel, session.id);
        this.sessions.set(session.id, { ...session, cols: message.cols, rows: message.rows });
        socket.deliver({
          type: "attached",
          channel,
          session,
          snapshot: { cols: message.cols, rows: message.rows, data: render(screen, message.cols, message.rows), modes: MODES },
        });
        if (this.scenario === "remote-answer" && session.id === "aurora") {
          setTimeout(() => {
            const first = this.approvals.find((a) => a.session === "aurora");
            if (first) this.answer(first.id, { decision: "allow" }, "MacBook Pro");
          }, 4000);
        }
        break;
      }
      case "detach":
        socket.channels.delete(message.channel);
        socket.deliver({ type: "detached", channel: message.channel });
        break;
      case "resize": {
        const id = socket.channels.get(message.channel);
        if (id) {
          const session = this.sessions.get(id);
          if (session) this.sessions.set(id, { ...session, cols: message.cols, rows: message.rows });
          this.redraw(id);
        }
        break;
      }
      case "input": {
        const id = socket.channels.get(message.channel);
        if (id) this.type(id, message.data);
        break;
      }
      case "rename":
        this.update(message.session, { name: message.name });
        break;
      case "approve":
        this.answer(message.approval, { decision: message.decision }, "browser");
        break;
    }
  }

  private subscribed(socket: MockSocket): void {
    socket.deliver({ type: "hello", protocol_version: PROTOCOL_VERSION, user: USER });
    socket.deliver({ type: "sessions", sessions: [...this.sessions.values()] });
    socket.deliver({ type: "approvals", approvals: this.approvals });
    if (this.scenario === "reconnecting" && this.socketsOpened === 1) {
      setTimeout(() => {
        this.refuseSockets = true;
        socket.close(1006);
      }, 1500);
    }
    if (this.scenario === "arrival" && this.socketsOpened === 1) {
      setTimeout(() => {
        this.request({
          id: "ap-check",
          session: "aurora-web",
          tool: "Bash",
          input: { command: "npm run check" },
          summary: "npm run check",
          description: "Type-check the Svelte project",
          permission_suggestions: [{ type: "addRules", rules: [{ toolName: "Bash", ruleContent: "npm run check:*" }] }],
          created_at: Date.now(),
          expires_at: Date.now() + 600_000,
        });
      }, 2500);
    }
  }

  /** Input from a client: a shell echoes and runs lines; an agent edits its input box. */
  private type(id: string, input: string): void {
    const screen = this.screens.get(id);
    if (!screen) return;
    // Escape sequences (arrows, Shift+Tab) move nothing in the fake.
    // eslint-disable-next-line no-control-regex -- stripping escape sequences is the point
    const keys = input.replace(/\x1b\[[0-9;]*[A-Za-z~]|\x1b./g, "");
    if (screen.kind === "shell") {
      this.typeShell(id, screen, keys);
      return;
    }
    for (const key of keys) {
      if (key === "\r") {
        if (!screen.input) continue;
        screen.transcript.push("", asked(screen.input));
        screen.input = "";
        this.update(id, { agent_state: "working", active_at: Date.now() });
      } else if (key === "\x7f") {
        screen.input = screen.input.slice(0, -1);
      } else if (key >= " ") {
        screen.input += key;
      }
    }
    this.redraw(id);
  }

  private typeShell(id: string, screen: Extract<Screen, { kind: "shell" }>, keys: string): void {
    let echo = "";
    for (const key of keys) {
      if (key === "\r") {
        const command = screen.input.trim();
        const output = command === "" ? "" : command === "ls" ? "README.md  package.json  src  tests\r\n" : `zsh: command not found: ${command.split(" ")[0] ?? ""}\r\n`;
        echo += `\r\n${output}${screen.prompt}`;
        screen.text += screen.input + `\r\n${output}${screen.prompt}`;
        screen.input = "";
        if (command) this.update(id, { last_line: command, active_at: Date.now() });
      } else if (key === "\x7f") {
        if (screen.input) {
          screen.input = screen.input.slice(0, -1);
          echo += "\b \b";
        }
      } else if (key >= " ") {
        screen.input += key;
        echo += key;
      }
    }
    this.output(id, echo);
  }

  private redraw(id: string): void {
    const screen = this.screens.get(id);
    if (screen?.kind !== "agent") return;
    for (const socket of this.sockets) {
      for (const [channel, session] of socket.channels) {
        if (session !== id) continue;
        const info = this.sessions.get(id);
        socket.deliverOutput(channel, render(screen, info?.cols ?? 47, info?.rows ?? 39));
      }
    }
  }

  private output(id: string, output: string): void {
    if (!output) return;
    for (const socket of this.sockets) {
      for (const [channel, session] of socket.channels) if (session === id) socket.deliverOutput(channel, output);
    }
  }

  private broadcast(message: ServerMessage): void {
    for (const socket of this.sockets) socket.deliver(message);
  }
}

export function createMockTransport(scenario: string): Transport {
  const backend = new MockBackend(scenario);
  return {
    fetch: (input, init) => backend.fetch(input, init),
    createSocket: () => backend.connect(),
    socketUrl: "mock://pi/api/ws",
    host: "pi.tail9c2.ts.net",
    webauthn: mockWebAuthn,
    webPush: mockWebPush(scenario === "push-on"),
  };
}
