import { useMutation } from "@tanstack/react-query";
import { Check, X } from "lucide-react";
import { type KeyboardEvent, type UIEvent, useCallback, useEffect, useState } from "react";
import { useApi } from "../../api/queries";
import type { Approval, ApprovalDecision, SessionInfo } from "../../api/types";
import { Button } from "../../components/Button";
import { InlineError } from "../../components/InlineError";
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

/** About five preview lines: the least the preview shrinks to before the sheet clips it. */
const PREVIEW_MIN_PX = 120;

interface Clip {
  /** The content is taller than the pane. */
  clipped: boolean;
  /** Scrolled to its end (or not scrolling at all). */
  atEnd: boolean;
  content: number;
}

function readClip(pane: HTMLElement): Clip {
  return {
    clipped: pane.scrollHeight > pane.clientHeight + 1,
    atEnd: pane.scrollTop + pane.clientHeight >= pane.scrollHeight - 1,
    content: pane.firstElementChild?.getBoundingClientRect().height ?? 0,
  };
}

const sameClip = (a: Clip, b: Clip) => a.clipped === b.clipped && a.atEnd === b.atEnd && a.content === b.content;

/**
 * The sheet's scrolling middle: the tool's description and the preview, never shorter than
 * 120px. A diff opens at its first change, one line of context above it, under its file header.
 * When the pane clips, a 24px fade says there is more and "Show all" raises the sheet to full
 * height; the action rows below never move.
 */
function PreviewPane({ approval, expanded, onExpand }: { approval: Approval; expanded: boolean; onExpand: () => void }) {
  const [clip, setClip] = useState<Clip>({ clipped: false, atEnd: true, content: 0 });
  const update = useCallback((pane: HTMLElement) => {
    const next = readClip(pane);
    setClip((current) => (sameClip(current, next) ? current : next));
  }, []);
  const attach = useCallback(
    (pane: HTMLDivElement | null) => {
      if (!pane) return;
      const anchor = pane.querySelector<HTMLElement>("[data-preview-anchor]");
      if (anchor) {
        const header = pane.querySelector<HTMLElement>("[data-preview-header]")?.offsetHeight ?? 0;
        pane.scrollTop = anchor.getBoundingClientRect().top - pane.getBoundingClientRect().top - header;
      }
      // Sizes change with the sheet (rotation, Show all) and with the content (its own Show all).
      const observer = new ResizeObserver(() => update(pane));
      observer.observe(pane);
      if (pane.firstElementChild) observer.observe(pane.firstElementChild);
      return () => observer.disconnect();
    },
    [update],
  );

  return (
    <>
      <div className="relative mt-3 flex min-h-0 flex-1 flex-col" style={{ minHeight: Math.min(PREVIEW_MIN_PX, clip.content) }}>
        <div ref={attach} onScroll={(event: UIEvent<HTMLDivElement>) => update(event.currentTarget)} className="min-h-0 flex-1 overflow-y-auto overscroll-contain">
          <div>
            {approval.description && <p className="mb-2 text-body">{approval.description}</p>}
            <ApprovalPreview approval={approval} />
          </div>
        </div>
        {clip.clipped && !clip.atEnd && (
          <div aria-hidden className="pointer-events-none absolute inset-x-0 bottom-0 h-6 bg-linear-to-t from-popover to-transparent" />
        )}
      </div>
      {clip.clipped && !expanded && (
        <Button variant="ghost" className="min-h-9 shrink-0 self-center text-footnote" onClick={onExpand}>
          Show all
        </Button>
      )}
    </>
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
  // The request whose preview was raised to full height with "Show all".
  const [expanded, setExpanded] = useState<string | null>(null);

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
    <Sheet
      open={shown !== null && !peeked}
      onDismiss={onPeek}
      labelledBy={`approval-${approval.id}`}
      size={expanded === approval.id ? "page" : "fit"}
      contained
      wideWidth={560}
    >
      <div
        className={cx(
          "flex min-h-0 flex-1 flex-col px-4 pb-[calc(var(--safe-bottom)+0.5rem)] wide:pt-4",
          "short:grid short:grid-cols-[minmax(0,1fr)_280px] short:grid-rows-[minmax(0,1fr)] short:gap-x-4",
        )}
        onKeyDown={onKeyDown}
      >
        <div className="flex min-h-0 flex-1 flex-col">
          <Header approval={approval} session={session} position={position} total={Math.max(queue.length, position)} now={now} />
          <PreviewPane key={approval.id} approval={approval} expanded={expanded === approval.id} onExpand={() => setExpanded(approval.id)} />
        </div>
        {/* An error appears above the actions, which stay put: the bottom sheet grows upwards. */}
        <div className="mt-4 flex shrink-0 flex-col short:mt-0 short:justify-end">
          {answer.isError && !resolution && (
            <InlineError alert className="mb-3">
              Couldn't send your answer. Check the connection and try again.
            </InlineError>
          )}
          <div
            key={approval.id}
            className="flex animate-[guard_500ms_linear] flex-col"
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
              </>
            )}
          </div>
        </div>
      </div>
    </Sheet>
  );
}
