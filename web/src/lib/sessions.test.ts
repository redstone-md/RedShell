import { describe, expect, it } from "vitest";
import type { Approval, SessionInfo } from "../api/types";
import { diffHunks } from "./diff";
import { approvalPreview, suggestionLabel } from "./preview";
import { groupInbox, type InboxRow, recentFolders, rowDetail } from "./sessions";

function session(id: string, fields: Partial<SessionInfo>): SessionInfo {
  return {
    id,
    name: null,
    title: id,
    kind: "agent",
    profile: "agent:claude",
    profile_name: "Claude Code",
    command: null,
    start_cwd: null,
    agent: "claude",
    agent_state: "idle",
    last_message: null,
    cwd: null,
    cols: 80,
    rows: 24,
    created_at: 0,
    active_at: 0,
    last_line: null,
    exit: null,
    pending_approvals: 0,
    ...fields,
  };
}

function approval(id: string, sessionId: string, fields: Partial<Approval> = {}): Approval {
  return {
    id,
    session: sessionId,
    tool: "Bash",
    input: { command: "npm ci" },
    summary: "npm ci",
    description: null,
    permission_suggestions: null,
    created_at: 0,
    expires_at: 600_000,
    ...fields,
  };
}

describe("groupInbox", () => {
  it("puts approvals before input, oldest first, then working, then the rest newest first", () => {
    const inbox = groupInbox(
      [
        session("input-old", { agent_state: "needs_input", active_at: 10 }),
        session("approval-new", { agent_state: "needs_approval", pending_approvals: 1 }),
        session("approval-old", { agent_state: "needs_approval", pending_approvals: 1 }),
        session("working", { agent_state: "working", active_at: 50 }),
        session("done", { agent_state: "finished", active_at: 40 }),
        session("shell", { kind: "shell", agent: null, agent_state: null, active_at: 90 }),
        session("failed", { kind: "ssh", agent: null, agent_state: null, exit: { code: 255, at: 5 }, active_at: 5 }),
      ],
      [approval("a1", "approval-new", { created_at: 30 }), approval("a2", "approval-old", { created_at: 20 })],
    );
    const ids = (rows: { session: SessionInfo }[]) => rows.map((row) => row.session.id);
    expect(ids(inbox.needsYou)).toEqual(["approval-old", "approval-new", "input-old"]);
    expect(ids(inbox.working)).toEqual(["working"]);
    expect(ids(inbox.recent)).toEqual(["shell", "done", "failed"]);
    expect(inbox.recent.at(-1)?.status).toEqual({ kind: "failed", code: 255 });
  });
});

describe("rowDetail", () => {
  const idle = (last_line: string): InboxRow => ({ session: session("s", { last_line }), status: { kind: "idle" }, approval: null });

  it("drops a last line that is only a prompt", () => {
    for (const prompt of ["> ", "$", " ❯ ", "›", "#", "%"]) expect(rowDetail(idle(prompt))).toBe("");
    expect(rowDetail(idle("andy@pi:~/src$"))).toBe("andy@pi:~/src$");
  });
});

describe("recentFolders", () => {
  it("lists distinct start folders, most recently active first, without SSH sessions", () => {
    const folders = recentFolders([
      session("a", { start_cwd: "/home/andy/src/a", active_at: 1 }),
      session("b", { start_cwd: "/home/andy/src/b", active_at: 3 }),
      session("a2", { start_cwd: "/home/andy/src/a", active_at: 2 }),
      session("ssh", { kind: "ssh", start_cwd: "/remote", active_at: 9 }),
    ]);
    expect(folders).toEqual(["/home/andy/src/b", "/home/andy/src/a"]);
  });
});

describe("approval previews", () => {
  it("diffs an edit with context around the change", () => {
    const hunks = diffHunks("a\nb\nc\nd\ne\nf\ng\nh", "a\nb\nc\nd\nE\nf\ng\nh");
    expect(hunks).toHaveLength(1);
    expect(hunks[0]?.map((line) => line.kind)).toEqual(["context", "context", "context", "del", "add", "context", "context", "context"]);
  });

  it("shows a new file as additions and other tools as fields", () => {
    const write = approvalPreview(approval("w", "s", { tool: "Write", input: { file_path: "/x.ts", content: "one\ntwo" } }));
    expect(write).toMatchObject({ kind: "diff", newFile: true, added: 2, removed: 0 });
    const fetch = approvalPreview(
      approval("f", "s", { tool: "WebFetch", input: { url: "https://x.dev/a/b", prompt: "Summarise the release notes", max_results: 3 } }),
    );
    expect(fetch).toEqual({
      kind: "fields",
      fields: [
        { label: "URL", value: "https://x.dev/a/b", prose: false },
        { label: "Prompt", value: "Summarise the release notes", prose: true },
        { label: "Max results", value: "3", prose: false },
      ],
    });
  });

  it("labels Always allow with the rule Claude suggests", () => {
    const rule = (toolName: string, ruleContent: string) => [{ type: "addRules", rules: [{ toolName, ruleContent }] }];
    expect(suggestionLabel(approval("a", "s", { permission_suggestions: rule("Bash", "npm ci:*") }))).toBe("npm ci:*");
    expect(suggestionLabel(approval("a", "s", { tool: "Edit", permission_suggestions: rule("Edit", "src/**") }))).toBe("Edit(src/**)");
    expect(suggestionLabel(approval("a", "s"))).toBeNull();
  });
});
