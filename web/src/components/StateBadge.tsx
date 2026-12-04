import { Check, Server, Square, Terminal, X } from "lucide-react";
import { useState } from "react";
import type { SessionKind } from "../api/types";
import { cx } from "../lib/platform";
import { agentIdentity, type SessionStatus, statusLabel } from "../lib/sessions";

/** The working cursor: a 6×11 block pulsing in one shared phase across the screen (§1.6). */
export function WorkingCursor() {
  const [delay] = useState(() => -(performance.now() % 2400));
  return (
    <span
      aria-hidden
      className="inline-block h-[11px] w-[6px] shrink-0 animate-cursor bg-state-working"
      style={{ animationDelay: `${delay}ms` }}
    />
  );
}

/** The agent tile: a mono monogram for agents, a terminal or server glyph otherwise. Never red. */
export function AgentTile({ kind, agent, size = "md" }: { kind: SessionKind; agent: string | null; size?: "md" | "sm" }) {
  return (
    <span
      aria-hidden
      className={cx(
        "flex shrink-0 items-center justify-center rounded-md bg-secondary text-foreground",
        size === "md" ? "size-8" : "size-7",
      )}
    >
      {agent ? (
        <span className="font-mono text-caption font-bold">{agentIdentity(agent).monogram}</span>
      ) : kind === "ssh" ? (
        <Server size={16} />
      ) : (
        <Terminal size={16} />
      )}
    </span>
  );
}

function Glyph({ status }: { status: SessionStatus }) {
  switch (status.kind) {
    case "approval":
      return <span className="size-2 rounded-full bg-state-attention" />;
    case "input":
      return <span className="size-2 rounded-full border-2 border-state-attention" />;
    case "working":
      return <WorkingCursor />;
    case "done":
      return <Check size={14} strokeWidth={2.25} />;
    case "idle":
      return <span className="size-2 rounded-full border-[1.5px] border-muted-foreground" />;
    case "ended":
      return <Square size={12} />;
    case "failed":
      return <X size={14} strokeWidth={2.25} />;
    case "running":
      return null;
  }
}

const TONE: Record<SessionStatus["kind"], string> = {
  approval: "rounded-full bg-attention-bg px-2 text-attention-fg",
  input: "rounded-full bg-attention-bg px-2 text-attention-fg",
  working: "text-foreground",
  done: "text-state-done",
  idle: "text-muted-foreground",
  ended: "text-muted-foreground",
  failed: "text-destructive",
  running: "",
};

/** The state badge of §3.6: glyph and word, a tinted pill only when the session needs you. */
export function StateBadge({ status, className }: { status: SessionStatus; className?: string }) {
  const label = statusLabel(status);
  if (!label) return null;
  return (
    <span
      key={status.kind}
      className={cx(
        "inline-flex min-h-5 shrink-0 animate-fade items-center gap-1.5 text-caption font-medium whitespace-nowrap",
        TONE[status.kind],
        className,
      )}
    >
      <span aria-hidden className="flex items-center">
        <Glyph status={status} />
      </span>
      <span className={status.kind === "failed" ? "tabular" : undefined}>{label}</span>
    </span>
  );
}
