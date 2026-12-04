import { useMutation } from "@tanstack/react-query";
import { Check, X } from "lucide-react";
import { type KeyboardEvent, useEffect, useState } from "react";
import { useApi } from "../../api/queries";
import type { Approval, ApprovalDecision, SessionInfo } from "../../api/types";
import { Button } from "../../components/Button";
import { Sheet } from "../../components/Sheet";
import { AgentTile } from "../../components/StateBadge";
import { focusOnMount } from "../../lib/dom";
import { useNow } from "../../lib/hooks";
import { cx, haptic } from "../../lib/platform";
import { approvalVerb, suggestionLabel } from "../../lib/preview";
import { agentIdentity, sessionTitle } from "../../lib/sessions";
import { clock, waited } from "../../lib/time";
import { type Resolution, useResolutions } from "../../state/live";
import { ApprovalPreview } from "./ApprovalPreview";

// The action rows ignore input for 500ms after a request appears (the `guard` animation on
// them): the sheet may rise while the user is typing.
const RESOLVED_LINGER_MS = 1200;
const COUNTDOWN_FROM_MS = 60_000;

type Answer = { decision: ApprovalDecision };

interface ApprovalSheetProps {
  session: SessionInfo;
  /** This session's waiting approvals, oldest first. */
  queue: Approval[];
  /** The displayed approval was dismissed into the peek bar. */
  peeked: boolean;
  onPeek: () => void;
  /** After "Answer in terminal" or "Open terminal": hand the keyboard to xterm. */
  onTerminal: () => void;
}

function Header({ approval, session, position, total, now }: { approval: Approval; session: SessionInfo; position: number; total: number; now: number }) {
  const agent = session.agent ? agentIdentity(session.agent, session.profile_name).short : sessionTitle(session);
  const left = approval.expires_at - now;
  return (
    <div data-sheet-handle className="flex items-start gap-3 pt-1">
      <AgentTile kind={session.kind} agent={session.agent} />
      <div className="min-w-0 flex-1">
        <h2 ref={focusOnMount} tabIndex={-1} id={`approval-${approval.id}`} className="text-heading outline-none focus:shadow-none">
          {agent} wants to {approvalVerb(approval.tool)}
        </h2>
        <p className="mt-0.5 truncate text-footnote text-muted-foreground">
          <span className="font-mono">{sessionTitle(session)}</span>
          {" · "}
          {left < COUNTDOWN_FROM_MS ? (
            <span className="text-state-warn tabular">expires in {clock(left)}</span>
          ) : (
            <span className="tabular">waiting {waited(approval.created_at, now)}</span>
          )}
        </p>
      </div>
      {total > 1 && (
        <span className="pt-0.5 text-footnote text-muted-foreground tabular">
          {position} of {total}
        </span>
      )}
    </div>
  );
}

function ResolvedLine({ resolution, agent }: { resolution: Resolution; agent: string }) {
  if (resolution.outcome === "timed_out") {
    return <p className="text-body text-muted-foreground">Timed out. {agent} will ask in the terminal.</p>;
  }
  const allowed = resolution.outcome === "allowed";
  const by = resolution.answeredBy;
  const where = by === null || by === "terminal" ? "in the terminal" : by === "browser" ? "in a browser" : `on ${by}`;
  return (
    <p className="flex min-h-13 items-center justify-center gap-2 text-body">
      {allowed ? <Check size={18} className="text-state-done" aria-hidden /> : <X size={18} className="text-muted-foreground" aria-hidden />}
      {allowed ? "Allowed" : resolution.outcome === "denied" ? "Denied" : "Answered"} {where}
    </p>
  );
}

/**
 * The approval sheet (§3.9): the request, its preview, and Allow / Deny / Always allow / Answer
 * in terminal under the thumb. Requests queue as "1 of N". Dismissing it answers nothing; an
 * answer from another device shows who gave it before the next request slides in.
 */
export function ApprovalSheet({ session, queue, peeked, onPeek, onTerminal }: ApprovalSheetProps) {
  const api = useApi();
  const resolutions = useResolutions();
  const now = useNow(1000);
  const [shown, setShown] = useState<Approval | null>(null);
  // The id of the request whose 500ms guard has run out (the guard animation's end).
  const [armed, setArmed] = useState<string | null>(null);
  const [mine, setMine] = useState<string[]>([]);

  // Follow the queue: show its head, and keep a resolved request on screen only to say how it ended.
  const head = queue[0] ?? null;
  const stillQueued = shown !== null && queue.some((a) => a.id === shown.id);
  const resolution = shown && !stillQueued ? resolutions[shown.id] : undefined;
  const lingers = resolution !== undefined && shown !== null && !mine.includes(shown.id) && resolution.outcome !== "gone";
  if (!lingers && shown?.id !== head?.id) setShown(head);

  // Allowed or denied elsewhere: say so for a moment, then move on. A timeout stays.
  const lingeringId = lingers && resolution.outcome !== "timed_out" ? shown.id : null;
  useEffect(() => {
    if (!lingeringId) return;
    const timer = setTimeout(() => setMine((ids) => [...ids, lingeringId]), RESOLVED_LINGER_MS);
    return () => clearTimeout(timer);
  }, [lingeringId]);

  const answer = useMutation({
    mutationFn: ({ approval, decision }: Answer & { approval: Approval }) => api.approvals.answer(approval.id, { decision }),
    onMutate: ({ approval }) => setMine((ids) => [...ids, approval.id]),
    onSuccess: (_, { decision }) => {
      if (decision === "terminal") onTerminal();
    },
    onError: (_, { approval }) => setMine((ids) => ids.filter((id) => id !== approval.id)),
  });

  // The last request stays rendered while the sheet slides away.
  const [last, setLast] = useState(shown);
  if (shown && shown !== last) setLast(shown);
  const visible = shown ?? last;
  if (!visible) return null;
  const approval = visible;
  const agent = session.agent ? agentIdentity(session.agent, session.profile_name).short : "The agent";
  const position = Math.max(1, queue.findIndex((a) => a.id === approval.id) + 1);

  const act = (choice: Answer) => {
    if (!shown || armed !== shown.id || answer.isPending || resolution) return;
    if (choice.decision !== "terminal") haptic(10);
    answer.mutate({ approval, ...choice });
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.target instanceof HTMLButtonElement && event.key === "Enter") return;
    const choice: Answer | null =
      event.key === "a" || event.key === "A"
        ? { decision: "allow" }
        : event.key === "d" || event.key === "D"
          ? { decision: "deny" }
          : event.key === "t" || event.key === "T"
            ? { decision: "terminal" }
            : null;
    if (event.key === "Enter") event.preventDefault();
    if (!choice || event.metaKey || event.ctrlKey || event.altKey) return;
    event.preventDefault();
    act(choice);
  };

  const suggestion = suggestionLabel(approval);

  return (
    <Sheet open={shown !== null && !peeked} onDismiss={onPeek} labelledBy={`approval-${approval.id}`} contained wideWidth={560}>
      <div className="flex min-h-0 flex-col px-4 pb-[calc(var(--safe-bottom)+0.5rem)] wide:pt-4" onKeyDown={onKeyDown}>
        <Header approval={approval} session={session} position={position} total={Math.max(queue.length, position)} now={now} />
        <div className="mt-3 min-h-0 flex-1 overflow-y-auto overscroll-contain">
          {approval.description && <p className="mb-2 text-body">{approval.description}</p>}
          <ApprovalPreview key={approval.id} approval={approval} />
        </div>
        <div
          key={approval.id}
          className="mt-4 flex shrink-0 animate-[guard_500ms_linear] flex-col"
          onAnimationEnd={(event) => {
            if (event.target === event.currentTarget) setArmed(approval.id);
          }}
        >
          {resolution ? (
            <>
              <ResolvedLine resolution={resolution} agent={agent} />
              {resolution.outcome === "timed_out" && (
                <Button size="large" className="mt-2" onClick={onTerminal}>
                  Open terminal
                </Button>
              )}
            </>
          ) : (
            <>
              {suggestion !== null && (
                <Button
                  className="mb-2 w-full"
                  keepLabel
                  pending={answer.isPending && answer.variables.decision === "allow_always"}
                  onClick={() => act({ decision: "allow_always" })}
                >
                  Always allow <span className="truncate font-mono text-mono-body text-muted-foreground">{suggestion}</span>
                </Button>
              )}
              <div className="grid grid-cols-[1fr_2fr] gap-2">
                <Button size="large" onClick={() => act({ decision: "deny" })} pending={answer.isPending && answer.variables.decision === "deny"}>
                  Deny
                </Button>
                <Button
                  size="large"
                  variant="primary"
                  onClick={() => act({ decision: "allow" })}
                  pending={answer.isPending && answer.variables.decision === "allow"}
                >
                  Allow
                </Button>
              </div>
              <Button variant="ghost" className="mt-1 w-full" onClick={() => act({ decision: "terminal" })}>
                Answer in terminal
              </Button>
              {answer.isError && (
                <p role="alert" className={cx("mt-1 text-center text-footnote text-destructive")}>
                  Couldn't send your answer. Check the connection and try again.
                </p>
              )}
            </>
          )}
        </div>
      </div>
    </Sheet>
  );
}
