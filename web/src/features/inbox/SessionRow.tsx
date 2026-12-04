import { type MouseEvent, type PointerEvent, useRef, useState } from "react";
import { Link } from "react-router";
import { Menu } from "../../components/Menu";
import { AgentTile, StateBadge } from "../../components/StateBadge";
import { followLink } from "../../lib/links";
import { useNav } from "../../lib/nav";
import { cx } from "../../lib/platform";
import { agentIdentity, type InboxRow, needsYou, rowDetail, sessionTitle, statusLabel } from "../../lib/sessions";
import { longAge, shortAge } from "../../lib/time";
import { useSessionActions } from "../sessions/SessionActions";

const LONG_PRESS_MS = 500;
const MOVE_TOLERANCE_PX = 10;

/** Long-press on touch, right-click with a mouse: opens the row's menu at the pointer. */
function useLongPress(open: (at: { x: number; y: number }) => void, follow: () => void) {
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const start = useRef<{ x: number; y: number } | null>(null);
  const fired = useRef(false);
  const cancel = () => {
    clearTimeout(timer.current);
    start.current = null;
  };
  return {
    onPointerDown: (event: PointerEvent) => {
      if (event.pointerType === "mouse") return;
      fired.current = false;
      start.current = { x: event.clientX, y: event.clientY };
      timer.current = setTimeout(() => {
        fired.current = true;
        if (start.current) open(start.current);
      }, LONG_PRESS_MS);
    },
    onPointerMove: (event: PointerEvent) => {
      if (start.current && Math.hypot(event.clientX - start.current.x, event.clientY - start.current.y) > MOVE_TOLERANCE_PX) {
        cancel();
      }
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenu: (event: MouseEvent) => {
      event.preventDefault();
      cancel();
      open({ x: event.clientX, y: event.clientY });
    },
    /** A long-press must not also open the session. */
    onClick: (event: MouseEvent) => {
      if (fired.current) {
        event.preventDefault();
        fired.current = false;
        return;
      }
      followLink(event, follow);
    },
  };
}

interface SessionRowProps {
  row: InboxRow;
  now: number;
  /** The wide layout's sidebar: flat 56px rows with a 28px tile. */
  flat?: boolean;
  selected?: boolean;
}

/** The inbox card (§3.5): tile, title and age, then the badge and what the session is doing. */
export function SessionRow({ row, now, flat = false, selected = false }: SessionRowProps) {
  const { session, status } = row;
  const [menuAt, setMenuAt] = useState<{ x: number; y: number } | null>(null);
  const actions = useSessionActions(session);
  const nav = useNav();
  const to = `/s/${encodeURIComponent(session.id)}`;
  const press = useLongPress(setMenuAt, () => nav.forward(to));
  const title = sessionTitle(session);
  const detail = rowDetail(row);
  const attention = needsYou(status);
  const label = [
    title,
    session.agent ? agentIdentity(session.agent, session.profile_name).full : null,
    statusLabel(status),
    longAge(session.active_at, now),
  ]
    .filter(Boolean)
    .join(", ");

  return (
    <div role="listitem" data-flip={session.id} className={cx(flat && "relative")}>
      <Link
        to={to}
        aria-label={label}
        aria-current={selected ? "page" : undefined}
        {...press}
        className={cx(
          "flex w-full items-center gap-3 text-left transition-colors duration-(--dur-press) select-none [-webkit-touch-callout:none]",
          "pressed:bg-accent hover:bg-accent",
          flat ? "min-h-14 px-4 py-2" : "min-h-17 px-3 py-3",
          // The row a menu belongs to stays tinted while the menu is open.
          (selected || menuAt) && "bg-accent",
          selected && "before:absolute before:inset-y-0 before:left-0 before:w-0.5 before:bg-primary",
        )}
      >
        <AgentTile kind={session.kind} agent={session.agent} size={flat ? "sm" : "md"} />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5" aria-hidden>
          <span className="flex items-baseline gap-2">
            <span className="flex-1 truncate text-body font-medium">{title}</span>
            <span className="shrink-0 text-footnote text-muted-foreground tabular">{shortAge(session.active_at, now)}</span>
          </span>
          <span className="flex min-w-0 items-center gap-1.5">
            <StateBadge status={status} />
            {/* A bare badge ("Ended") and its detail need a separator; a pill is its own. */}
            {detail && statusLabel(status) && !attention && <span className="text-muted-foreground">·</span>}
            {detail && (
              <span className={cx("truncate font-mono text-mono-body", attention ? "text-foreground" : "text-muted-foreground")}>
                {detail}
              </span>
            )}
          </span>
        </span>
      </Link>
      {menuAt && <Menu at={menuAt} label={title} items={actions.items} onClose={() => setMenuAt(null)} />}
      {actions.dialogs}
    </div>
  );
}
