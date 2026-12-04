import type { Approval, BrowserSession, Device, Passkey, Profile, PushSubscriptionInfo, SessionInfo, SshHost } from "../types";
import {
  asked,
  claudeScreen,
  codexScreen,
  dim,
  fail,
  opencodeScreen,
  pass,
  result,
  said,
  type Screen,
  shellScreen,
  tool,
} from "./screens";

export const HOME = "/home/andy";
const PROFILE_NAMES: Record<string, string> = { claude: "Claude Code", codex: "Codex", opencode: "OpenCode" };

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export interface Seed {
  sessions: SessionInfo[];
  screens: Map<string, Screen>;
  approvals: Approval[];
}

function session(fields: Partial<SessionInfo> & Pick<SessionInfo, "id" | "title" | "kind">, now: number): SessionInfo {
  return {
    name: null,
    profile: null,
    agent: null,
    agent_state: null,
    last_message: null,
    cwd: null,
    profile_name: null,
    command: null,
    start_cwd: null,
    cols: 47,
    rows: 39,
    created_at: now - DAY,
    active_at: now,
    last_line: null,
    exit: null,
    pending_approvals: 0,
    ...fields,
  };
}

function bashApproval(now: number, approvalTimeoutMs: number): Approval {
  return {
    id: "ap-npm-ci",
    session: "aurora",
    tool: "Bash",
    input: { command: "rm -rf node_modules && npm ci", description: "Reinstall dependencies from scratch" },
    summary: "rm -rf node_modules && npm ci",
    description: "Reinstall dependencies from scratch",
    permission_suggestions: [
      { type: "addRules", rules: [{ toolName: "Bash", ruleContent: "npm ci:*" }], behavior: "allow", destination: "localSettings" },
    ],
    created_at: now - 2 * MINUTE,
    expires_at: now - 2 * MINUTE + approvalTimeoutMs,
  };
}

function editApproval(now: number): Approval {
  return {
    id: "ap-edit-feed",
    session: "aurora",
    tool: "Edit",
    input: {
      file_path: "/home/andy/src/aurora/src/lib/feed.ts",
      old_string: [
        "/** The release feed for the home page, newest first. */",
        "export async function loadFeed(params: URLSearchParams) {",
        "  const limit = Number(params.get(\"limit\") ?? 20)",
        "  const releases = await getReleases()",
        "  return releases.slice(0, limit)",
        "}",
        "",
        "export const prerender = false",
      ].join("\n"),
      new_string: [
        "/** The release feed for the home page, newest first. */",
        "export async function loadFeed(params: URLSearchParams) {",
        "  const limit = Number(params.get(\"limit\") ?? 20)",
        "  const range = parseRange(params)",
        "  const releases = await getReleases({ range })",
        "  return releases.slice(0, limit)",
        "}",
        "",
        "export const prerender = false",
      ].join("\n"),
    },
    summary: "src/lib/feed.ts",
    description: null,
    permission_suggestions: [
      { type: "addRules", rules: [{ toolName: "Edit", ruleContent: "src/**" }], behavior: "allow", destination: "localSettings" },
    ],
    created_at: now - 12_000,
    expires_at: now + 588_000,
  };
}

/** A new file longer than a landscape sheet shows: the preview clips, fades and offers Show all. */
function writeApproval(now: number): Approval {
  const content = [
    'import { describe, expect, it } from "vitest";',
    'import { parseRange } from "./range";',
    "",
    'describe("parseRange", () => {',
    '  it("defaults to the last 30 days", () => {',
    '    expect(parseRange(new URLSearchParams())).toEqual({ days: 30 });',
    "  });",
    "",
    '  it("reads ?days", () => {',
    '    expect(parseRange(new URLSearchParams("days=7"))).toEqual({ days: 7 });',
    "  });",
    "",
    '  it("ignores a range that is not a number", () => {',
    '    expect(parseRange(new URLSearchParams("days=soon"))).toEqual({ days: 30 });',
    "  });",
    "});",
  ].join("\n");
  return {
    id: "ap-write-range-test",
    session: "aurora",
    tool: "Write",
    input: { file_path: "/home/andy/src/aurora/src/lib/range.test.ts", content },
    summary: "src/lib/range.test.ts",
    description: null,
    permission_suggestions: null,
    created_at: now - 8_000,
    expires_at: now + 592_000,
  };
}

function fetchApproval(now: number): Approval {
  return {
    id: "ap-fetch",
    session: "aurora",
    tool: "WebFetch",
    input: {
      url: "https://docs.npmjs.com/cli/v10/commands/npm-ci",
      prompt: "Summarise when npm ci refuses to run and what it does with an existing node_modules folder.",
    },
    summary: "docs.npmjs.com",
    description: null,
    permission_suggestions: null,
    created_at: now - 30_000,
    expires_at: now + 570_000,
  };
}

/** An agent session started from its profile in a folder under the home. */
function agentSession(
  id: string,
  agent: string,
  state: SessionInfo["agent_state"],
  age: number,
  fields: Partial<SessionInfo>,
  now: number,
): SessionInfo {
  return session(
    { id, title: id, kind: "agent", profile: `agent:${agent}`, agent, agent_state: state, cwd: `${HOME}/src/${id}`, start_cwd: `${HOME}/src/${id}`, profile_name: PROFILE_NAMES[agent] ?? agent, active_at: now - age, ...fields },
    now,
  );
}

function seedSessions(now: number, pending: number): SessionInfo[] {
  return [
    agentSession("aurora", "claude", "needs_approval", 2 * MINUTE, { last_line: "Waiting for permission…", pending_approvals: pending }, now),
    agentSession(
      "api-gateway",
      "codex",
      "needs_input",
      14 * MINUTE,
      {
        last_message: "Which port should the gateway listen on? 8080 is taken by the dashboard.",
        last_line: "Which port should the gateway listen on?",
      },
      now,
    ),
    agentSession("aurora-web", "opencode", "working", 5_000, { last_line: "Reading src/routes/+page.svelte" }, now),
    agentSession("docs", "claude", "finished", HOUR + 4 * MINUTE, { last_message: "Updated REMOTE.md and the endpoint table.", last_line: "Updated REMOTE.md and the endpoint table." }, now),
    agentSession("scratch", "claude", "idle", 2 * HOUR + 10 * MINUTE, { last_line: "> " }, now),
    session({ id: "shell-aurora", title: "~/src/aurora", kind: "shell", profile: "shell", profile_name: "zsh", cwd: `${HOME}/src/aurora`, start_cwd: `${HOME}/src/aurora`, active_at: now - 3 * HOUR, last_line: "andy@pi:~/src/aurora$" }, now),
    session(
      {
        id: "build",
        title: "make release",
        kind: "shell",
        profile: "shell",
        profile_name: "zsh",
        cwd: `${HOME}/src/redshell`,
        start_cwd: `${HOME}/src/redshell`,
        active_at: now - 5 * HOUR,
        last_line: "Finished release [optimized] target(s) in 4m 12s",
        exit: { code: 0, at: now - 5 * HOUR },
      },
      now,
    ),
    session(
      {
        id: "prod-api",
        title: "prod-api",
        kind: "ssh",
        profile: "ssh:prod-api",
        profile_name: "prod-api",
        active_at: now - 4 * DAY,
        last_line: "Connection closed by 10.0.4.12 port 22",
        exit: { code: 255, at: now - 4 * DAY },
      },
      now,
    ),
  ];
}

function seedScreens(): Map<string, Screen> {
  const prodApi = shellScreen("deploy", "prod-api", "~", [["sudo systemctl restart api", []]]);
  return new Map<string, Screen>([
    [
      "aurora",
      claudeScreen([
        asked("Run the tests and fix anything that fails"),
        "",
        said("I'll run the test suite first."),
        "",
        tool("Bash", "npm run test -- --watch=false"),
        ...result(pass("src/lib/feed.test.ts", 14), pass("src/routes/api.test.ts", 9), fail("src/lib/install.test.ts")),
        "",
        said("The lockfile no longer matches package.json. I'll reinstall from scratch."),
        "",
        tool("Bash", "rm -rf node_modules && npm ci"),
        ...result(dim("Waiting for permission…")),
      ]),
    ],
    [
      "api-gateway",
      codexScreen([
        asked("Add a health check endpoint to the gateway"),
        "",
        "• Added GET /healthz in src/server.ts",
        "• Wired it into the readiness probe.",
        "",
        "• Which port should the gateway listen on?",
        "  8080 is taken by the dashboard.",
      ]),
    ],
    [
      "aurora-web",
      opencodeScreen([
        asked("Move the release list to the new feed API"),
        "",
        `${dim("│")} Read src/lib/api.ts`,
        `${dim("│")} Read src/routes/+page.ts`,
        `${dim("│")} Reading src/routes/+page.svelte`,
      ]),
    ],
    [
      "docs",
      claudeScreen([
        asked("Document the new endpoints in REMOTE.md"),
        "",
        tool("Update", "docs/REMOTE.md"),
        ...result(`Updated docs/REMOTE.md with ${dim("42 additions")}`),
        "",
        said("Updated REMOTE.md and the endpoint table."),
      ]),
    ],
    ["scratch", claudeScreen([])],
    [
      "shell-aurora",
      shellScreen("andy", "pi", "~/src/aurora", [
        ["git status", ["On branch main", "Your branch is up to date with 'origin/main'.", "", "nothing to commit, working tree clean"]],
      ]),
    ],
    [
      "build",
      shellScreen("andy", "pi", "~/src/redshell", [
        ["make release", ["   Compiling redshell-server v0.0.3", "    Finished release [optimized] target(s) in 4m 12s"]],
      ]),
    ],
    [
      "prod-api",
      { ...prodApi, text: `${prodApi.text}client_loop: send disconnect: Broken pipe\r\nConnection closed by 10.0.4.12 port 22\r\n` },
    ],
  ]);
}

/** The sessions, screens and approvals a scenario starts with. */
export function seed(scenario: string, now: number): Seed {
  if (scenario === "empty") return { sessions: [], screens: new Map(), approvals: [] };

  const approvalTimeout = scenario === "expiring" ? 2 * MINUTE + 45_000 : 10 * MINUTE;
  const queue: Record<string, Approval[]> = {
    diff: [editApproval(now)],
    other: [fetchApproval(now)],
    write: [writeApproval(now)],
  };
  const approvals = queue[scenario] ?? [bashApproval(now, approvalTimeout), editApproval(now)];
  return { sessions: seedSessions(now, approvals.length), screens: seedScreens(), approvals };
}

export const profiles: Profile[] = [
  { id: "agent:claude", name: "Claude Code", kind: "agent", description: "claude", available: true, group: null },
  { id: "agent:codex", name: "Codex", kind: "agent", description: "codex", available: true, group: null },
  { id: "agent:opencode", name: "OpenCode", kind: "agent", description: "opencode", available: false, group: null },
  { id: "shell", name: "zsh", kind: "shell", description: "/usr/bin/zsh", available: true, group: null },
  { id: "shell:bash", name: "bash", kind: "shell", description: "/bin/bash", available: true, group: null },
  { id: "ssh:prod-api", name: "prod-api", kind: "ssh", description: "deploy@10.0.4.12", available: true, group: "Production" },
  { id: "ssh:staging", name: "staging", kind: "ssh", description: "andy@staging.internal", available: true, group: "Production" },
  { id: "ssh:nas", name: "nas", kind: "ssh", description: "andy@nas.local", available: true, group: null },
  { id: "ssh:gpu-box", name: "gpu-box", kind: "ssh", description: "andy@192.168.1.40", available: true, group: "From ~/.ssh/config" },
];

export const hosts: SshHost[] = [
  {
    name: "prod-api",
    host: "10.0.4.12",
    user: "deploy",
    group: "Production",
    forward_agent: true,
    forwards: [
      { kind: "local", bind_port: 5432, target_host: "db.internal", target_port: 5432, label: "Postgres", auto_start: true },
      { kind: "dynamic", bind_port: 1080 },
    ],
    origin: "redshell",
  },
  { name: "staging", host: "staging.internal", user: "andy", group: "Production", startup_command: "cd /srv/app", origin: "redshell" },
  { name: "nas", host: "nas.local", user: "andy", origin: "redshell" },
  { name: "gpu-box", host: "192.168.1.40", user: "andy", identity_file: "~/.ssh/id_ed25519", origin: "ssh_config" },
];

/** A folder as the server reads one: `~` is the home, and a trailing slash doesn't matter. */
export function folder(path: string): string {
  const expanded = path === "~" || path.startsWith("~/") ? HOME + path.slice(1) : path;
  return expanded.length > 1 ? expanded.replace(/\/+$/, "") : expanded;
}

/** A small folder tree for "Other folder…" completion (`GET /api/fs/folders`). */
export const folderTree: Record<string, string[]> = {
  "/": ["bin", "etc", "home", "opt", "srv", "usr", "var"],
  "/home": ["andy"],
  [HOME]: [".config", "Downloads", "notes", "src"],
  [`${HOME}/src`]: ["api-gateway", "aurora", "aurora-web", "docs", "redshell", "scratch"],
  [`${HOME}/src/aurora`]: ["scripts", "src", "tests"],
};

export function passkeys(now: number, scenario: string): Passkey[] {
  if (scenario === "no-passkeys") return [];
  return [
    { id: 1, name: "iPhone", created_at: Date.parse("2026-03-03T10:00:00Z"), last_used_at: now - HOUR },
    { id: 2, name: "MacBook Pro", created_at: Date.parse("2026-03-12T10:00:00Z"), last_used_at: now - 2 * DAY },
  ];
}

export function devices(now: number): Device[] {
  return [
    { id: 1, name: "MacBook Pro", created_at: now - 30 * DAY, last_seen_at: now - 5 * MINUTE, last_ip: "100.64.0.2", current: false },
    { id: 2, name: "Workstation", created_at: now - 60 * DAY, last_seen_at: now - 3 * DAY, last_ip: "100.64.0.7", current: false },
  ];
}

export function browsers(now: number): BrowserSession[] {
  return [
    {
      id: 10,
      name: "Safari on iPhone",
      created_at: now - 3 * DAY,
      last_seen_at: now,
      expires_at: now + 27 * DAY,
      last_ip: "100.64.0.9",
      user_agent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_2 like Mac OS X) AppleWebKit/605.1.15 Version/18.2 Mobile/15E148 Safari/604.1",
      current: true,
    },
    {
      id: 11,
      name: "Chrome on Windows",
      created_at: now - 9 * DAY,
      last_seen_at: now - 6 * HOUR,
      expires_at: now + 21 * DAY,
      last_ip: "100.64.0.2",
      user_agent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36",
      current: false,
    },
  ];
}

/** The account's push subscriptions: another browser's, and this one's at `current` when given. */
export function pushSubscriptions(now: number, current: string | null): PushSubscriptionInfo[] {
  const mine: PushSubscriptionInfo[] = current
    ? [{ endpoint: current, events: ["approval_requested", "needs_input", "finished", "failed"], created_at: now - 3 * DAY, current: true }]
    : [];
  return [
    ...mine,
    {
      endpoint: "https://fcm.googleapis.com/fcm/send/mock-workstation",
      events: ["approval_requested", "needs_input", "failed"],
      created_at: now - 9 * DAY,
      current: false,
    },
  ];
}
