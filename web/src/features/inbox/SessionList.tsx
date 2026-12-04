import { Terminal } from "lucide-react";
import { type RefObject, useLayoutEffect, useRef, useState } from "react";
import { useApi, useApprovals, useSessions } from "../../api/queries";
import { Button } from "../../components/Button";
import { Group, SectionHeader } from "../../components/List";
import { prefersReducedMotion } from "../../lib/dom";
import { useNow } from "../../lib/hooks";
import { cx, shortHost } from "../../lib/platform";
import { groupInbox, type InboxRow } from "../../lib/sessions";
import { useConnection } from "../../state/connection";
import { useUi } from "../../state/ui";
import { SessionRow } from "./SessionRow";

const RECENT_LIMIT = 20;

/** FLIP-animates rows that changed place (240ms), so a session rising into Needs you is seen to travel. */
function useFlip(container: RefObject<HTMLElement | null>, order: string) {
  const positions = useRef(new Map<string, number>());
  useLayoutEffect(() => {
    const root = container.current;
    if (!root) return;
    const next = new Map<string, number>();
    const animate = !prefersReducedMotion();
    for (const element of root.querySelectorAll<HTMLElement>("[data-flip]")) {
      const id = element.dataset.flip ?? "";
      const top = element.getBoundingClientRect().top;
      next.set(id, top);
      const before = positions.current.get(id);
      if (animate && before !== undefined && Math.abs(before - top) > 1) {
        element.animate([{ transform: `translateY(${before - top}px)` }, { transform: "translateY(0)" }], {
          duration: 240,
          easing: "cubic-bezier(0.23, 1, 0.32, 1)",
        });
      }
    }
    positions.current = next;
  }, [container, order]);
}

function Skeleton() {
  return (
    <div aria-hidden className="animate-[fade_1ms_300ms_both]">
      <Group>
        {[0, 1, 2].map((i) => (
          <div key={i} className="flex h-17 items-center gap-3 px-3">
            <div className="size-8 rounded-md bg-muted" />
            <div className="flex flex-1 flex-col gap-2">
              <div className="h-3.5 w-2/5 rounded-sm bg-muted" />
              <div className="h-3 w-[70%] rounded-sm bg-muted" />
            </div>
          </div>
        ))}
      </Group>
    </div>
  );
}

function Rows({ rows, now, flat, selected }: { rows: InboxRow[]; now: number; flat: boolean; selected?: string }) {
  const content = rows.map((row) => (
    <SessionRow key={row.session.id} row={row} now={now} flat={flat} selected={row.session.id === selected} />
  ));
  if (flat) return <div role="list">{content}</div>;
  return <Group className="[--row-inset:3.5rem]">{content}</Group>;
}

interface SessionListProps {
  /** Sidebar rows in the wide layout. */
  flat?: boolean;
  selected?: string;
}

/** The inbox: Needs you, Working, Recent, with the loading, empty and error states of §4.4. */
export function SessionList({ flat = false, selected }: SessionListProps) {
  const api = useApi();
  const sessions = useSessions();
  const approvals = useApprovals();
  const stale = useConnection((state) => state.stale || !state.online);
  const openNewSession = useUi((state) => state.setNewSessionOpen);
  const [showAll, setShowAll] = useState(false);
  const ticking = useNow();
  // Times freeze while the connection is down: they would otherwise claim a freshness we lack.
  const [frozen, setFrozen] = useState(ticking);
  if (!stale && frozen !== ticking) setFrozen(ticking);
  const now = stale ? frozen : ticking;

  const container = useRef<HTMLDivElement>(null);
  const inbox = groupInbox(sessions.data ?? [], approvals.data ?? []);
  const order = [...inbox.needsYou, ...inbox.working, ...inbox.recent].map((row) => row.session.id).join(",");
  useFlip(container, order);

  if (sessions.isPending) return <Skeleton />;

  if (sessions.isError) {
    return (
      <div className="flex flex-col items-center gap-4 px-8 pt-24 text-center">
        <p className="text-body text-muted-foreground">Couldn't load sessions.</p>
        <Button onClick={() => void sessions.refetch()}>Retry</Button>
      </div>
    );
  }

  if (sessions.data.length === 0) {
    return (
      <div className="flex flex-col items-center px-8 pt-[18vh] text-center">
        <Terminal size={40} className="text-muted-foreground" aria-hidden />
        <h2 className="mt-4 text-heading">No sessions yet</h2>
        <p className="mt-1 text-body text-muted-foreground">
          Start an agent, a shell or an SSH session on {shortHost(api.host)}.
        </p>
        <Button variant="primary" className="mt-4" onClick={() => openNewSession(true)}>
          New session
        </Button>
      </div>
    );
  }

  const recent = showAll ? inbox.recent : inbox.recent.slice(0, RECENT_LIMIT);
  const groups = [
    { id: "needs-you", title: "Needs you", rows: inbox.needsYou },
    { id: "working", title: "Working", rows: inbox.working },
    { id: "recent", title: "Recent", rows: recent },
  ].filter((group) => group.rows.length > 0);

  return (
    <div ref={container} className={cx("transition-opacity duration-(--dur-fast)", stale && "opacity-60")}>
      {groups.map((group) => (
        <section key={group.id} aria-labelledby={`group-${group.id}`} className={flat ? "mt-4 first:mt-0" : "mt-6 first:mt-0"}>
          <SectionHeader id={`group-${group.id}`} count={group.id === "recent" ? undefined : group.rows.length}>
            {group.title}
          </SectionHeader>
          <Rows rows={group.rows} now={now} flat={flat} selected={selected} />
        </section>
      ))}
      {!showAll && inbox.recent.length > RECENT_LIMIT && (
        <div className="mt-2 flex justify-center">
          <Button variant="ghost" onClick={() => setShowAll(true)}>
            Show all sessions
          </Button>
        </div>
      )}
    </div>
  );
}
