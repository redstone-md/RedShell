import type { Approval, CreateSessionRequest, SessionInfo } from "../api/types";

/** How a session presents its agent: "Claude wants to run", the CC tile, "Message Claude". */
export interface AgentIdentity {
  /** In sentences: "Claude", "Codex". */
  short: string;
  /** In lists: "Claude Code". */
  full: string;
  monogram: string;
}

const KNOWN_AGENTS: Record<string, AgentIdentity> = {
  claude: { short: "Claude", full: "Claude Code", monogram: "CC" },
  codex: { short: "Codex", full: "Codex", monogram: "CX" },
  opencode: { short: "OpenCode", full: "OpenCode", monogram: "OC" },
};

/** `profileName` (the session's `profile_name`) names agents this table doesn't know. */
export function agentIdentity(agent: string, profileName?: string | null): AgentIdentity {
  const known = KNOWN_AGENTS[agent];
  if (known) return known;
  const name = profileName ?? agent.charAt(0).toUpperCase() + agent.slice(1);
  return { short: name, full: name, monogram: agent.slice(0, 2).toUpperCase() };
}

/** The agent id of a profile id (`agent:claude` → `claude`), for profiles before they run. */
export function profileAgent(profileId: string): string | null {
  return profileId.startsWith("agent:") ? profileId.slice("agent:".length) : null;
}

export function sessionTitle(session: SessionInfo): string {
  return session.name ?? session.title;
}

/** Everything a state badge can say (§1.2 of the visual contract). */
export type SessionStatus =
  | { kind: "approval" }
  | { kind: "input" }
  | { kind: "working" }
  | { kind: "done" }
  | { kind: "idle" }
  | { kind: "ended" }
  | { kind: "failed"; code: number | null }
  /** A shell or SSH session that is still running: no badge. */
  | { kind: "running" };

export function sessionStatus(session: SessionInfo): SessionStatus {
  if (session.exit) {
    return session.exit.code === 0 ? { kind: "ended" } : { kind: "failed", code: session.exit.code };
  }
  if (session.pending_approvals > 0) return { kind: "approval" };
  switch (session.agent_state) {
    case "needs_approval":
      return { kind: "approval" };
    case "needs_input":
      return { kind: "input" };
    case "working":
      return { kind: "working" };
    case "finished":
      return { kind: "done" };
    case "idle":
      return { kind: "idle" };
    case null:
      return { kind: "running" };
  }
}

/** The words of each state, as the badge and screen readers say them. */
export function statusLabel(status: SessionStatus): string | null {
  switch (status.kind) {
    case "approval":
      return "Approval";
    case "input":
      return "Your turn";
    case "working":
      return "Working";
    case "done":
      return "Done";
    case "idle":
      return "Idle";
    case "ended":
      return "Ended";
    case "failed":
      return status.code === null ? "Failed" : `Failed · ${status.code}`;
    case "running":
      return null;
  }
}

export const needsYou = (status: SessionStatus) => status.kind === "approval" || status.kind === "input";

export interface InboxRow {
  session: SessionInfo;
  status: SessionStatus;
  /** The oldest approval waiting in this session, if any. */
  approval: Approval | null;
}

export interface Inbox {
  needsYou: InboxRow[];
  working: InboxRow[];
  recent: InboxRow[];
}

/**
 * The inbox order: Needs you (approvals, then input, oldest first, since the oldest has waited
 * longest), Working (most recent first), then Recent (everything else, most recent first).
 */
export function groupInbox(sessions: SessionInfo[], approvals: Approval[]): Inbox {
  const oldestApproval = new Map<string, Approval>();
  for (const approval of approvals) {
    const current = oldestApproval.get(approval.session);
    if (!current || approval.created_at < current.created_at) oldestApproval.set(approval.session, approval);
  }
  const rows = sessions.map((session) => ({
    session,
    status: sessionStatus(session),
    approval: oldestApproval.get(session.id) ?? null,
  }));
  const waitingSince = (row: InboxRow) => row.approval?.created_at ?? row.session.active_at;
  const newestFirst = (a: InboxRow, b: InboxRow) => b.session.active_at - a.session.active_at;

  return {
    needsYou: rows
      .filter((row) => needsYou(row.status))
      .sort((a, b) => {
        if (a.status.kind !== b.status.kind) return a.status.kind === "approval" ? -1 : 1;
        return waitingSince(a) - waitingSince(b);
      }),
    working: rows.filter((row) => row.status.kind === "working").sort(newestFirst),
    recent: rows.filter((row) => !needsYou(row.status) && row.status.kind !== "working").sort(newestFirst),
  };
}

const VERB_BY_TOOL: Record<string, string> = { Edit: "edit", MultiEdit: "edit", Write: "create", NotebookEdit: "edit" };

/** A line that is only a prompt (`>`, `$`, `❯`…) says nothing about the session. */
const PROMPT_ONLY = /^[\s>$❯›#%]*$/;

const meaningful = (line: string | null) => (line === null || PROMPT_ONLY.test(line) ? null : line.trim());

/** The second line of a row: what the agent wants, or the last thing it printed. */
export function rowDetail(row: InboxRow): string {
  if (row.approval) {
    const verb = VERB_BY_TOOL[row.approval.tool];
    return verb ? `${verb} ${row.approval.summary}` : row.approval.summary;
  }
  if (row.status.kind === "input" || row.status.kind === "done") {
    return meaningful(row.session.last_message) ?? meaningful(row.session.last_line) ?? "";
  }
  return meaningful(row.session.last_line) ?? "";
}

/** "ssh:prod-api" → "prod-api". */
export function sshHostName(session: SessionInfo): string | null {
  return session.profile?.startsWith("ssh:") ? session.profile.slice("ssh:".length) : null;
}

/** The folders sessions were last started in, newest first: New session's recent folders. */
export function recentFolders(sessions: SessionInfo[], limit = 5): string[] {
  const folders: string[] = [];
  for (const session of [...sessions].sort((a, b) => b.active_at - a.active_at)) {
    const folder = session.start_cwd ?? session.cwd;
    if (folder && session.kind !== "ssh" && !folders.includes(folder)) folders.push(folder);
    if (folders.length === limit) break;
  }
  return folders;
}

/** How to start a session again: its profile or command, in the folder it started in. */
export function restartRequest(session: SessionInfo): CreateSessionRequest | null {
  const cwd = session.start_cwd ?? undefined;
  if (session.profile) return { profile: session.profile, cwd };
  if (session.command) return { command: session.command, cwd };
  return null;
}
