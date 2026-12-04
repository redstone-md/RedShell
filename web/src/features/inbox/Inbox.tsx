import { Plus, Server, Settings, WifiOff } from "lucide-react";
import { Link, NavLink } from "react-router";
import { followLink } from "../../lib/links";
import { useApi, useSessions } from "../../api/queries";
import { Button } from "../../components/Button";
import { buttonClass } from "../../components/styles";
import { Screen } from "../../components/Screen";
import { useNav } from "../../lib/nav";
import { cx } from "../../lib/platform";
import { useConnection } from "../../state/connection";
import { useUi } from "../../state/ui";
import { SessionList } from "./SessionList";

/**
 * "Reconnecting…" or "Offline…", 32px under the nav row with 12px under it; it collapses when the
 * connection returns. While the list itself failed to load, its error says enough on its own.
 */
export function ConnectionStrip() {
  const stale = useConnection((state) => state.stale);
  const online = useConnection((state) => state.online);
  const listFailed = useSessions().isError;
  const shown = (stale || !online) && !listFailed;
  return (
    <div
      aria-live="polite"
      className={cx("grid transition-[grid-template-rows] duration-(--dur-fast) ease-out", shown ? "grid-rows-[1fr]" : "grid-rows-[0fr]")}
    >
      <div className="overflow-hidden">
        {shown && (
          <div className="pb-3">
            <p className="flex h-8 items-center justify-center gap-2 bg-muted text-footnote">
              <WifiOff size={14} className="text-state-warn" aria-hidden />
              {online ? "Reconnecting…" : "Offline. Showing the last known state."}
            </p>
          </div>
        )}
      </div>
    </div>
  );
}

function NewSessionButton() {
  const openNewSession = useUi((state) => state.setNewSessionOpen);
  return (
    <Button variant="ghost" size="icon" aria-label="New session" onClick={() => openNewSession(true)}>
      <Plus size={22} aria-hidden />
    </Button>
  );
}

function HeaderActions() {
  const nav = useNav();
  return (
    <>
      <Link to="/settings" aria-label="Settings" className={buttonClass("ghost", "icon")} onClick={(event) => followLink(event, () => nav.forward("/settings"))}>
        <Settings size={20} aria-hidden />
      </Link>
      <NewSessionButton />
    </>
  );
}

/** A sidebar footer row; the current one has the selected row's fill and red edge. */
const footerRow = ({ isActive }: { isActive: boolean }) =>
  cx(
    "relative flex h-10 items-center gap-3 overflow-hidden rounded-md px-3 text-body hover:bg-accent pressed:bg-accent",
    isActive && "bg-accent before:absolute before:inset-y-0 before:left-0 before:w-0.5 before:bg-primary",
  );

/** The phone's home: the inbox (§4.4). */
export function Inbox() {
  const api = useApi();
  return (
    <Screen largeTitle="Sessions" subtitle={api.host} actions={<HeaderActions />} strip={<ConnectionStrip />}>
      <SessionList />
    </Screen>
  );
}

/** The wide layout's sidebar (§4.10): flat rows, SSH hosts and Settings in the footer. */
export function Sidebar({ selected }: { selected?: string }) {
  const api = useApi();
  return (
    <aside className="flex h-dvh w-80 shrink-0 flex-col border-r border-border bg-sidebar pl-(--safe-left)">
      <div className="flex items-start gap-1 px-1 pt-[calc(var(--safe-top)+0.5rem)] pb-3">
        <div className="min-w-0 flex-1 px-3 pt-2">
          <h1 className="text-heading">Sessions</h1>
          <p className="truncate font-mono text-footnote text-muted-foreground">{api.host}</p>
        </div>
        {/* Settings is in the footer, so the header keeps only New session. */}
        <NewSessionButton />
      </div>
      <ConnectionStrip />
      <nav aria-label="Sessions" className="flex-1 overflow-y-auto pt-2 pb-4">
        <SessionList flat selected={selected} />
      </nav>
      <div className="flex flex-col gap-0.5 border-t border-border p-2 pb-[calc(var(--safe-bottom)+0.5rem)]">
        <NavLink to="/hosts" className={footerRow}>
          <Server size={20} className="text-muted-foreground" aria-hidden /> SSH hosts
        </NavLink>
        <NavLink to="/settings" className={footerRow}>
          <Settings size={20} className="text-muted-foreground" aria-hidden /> Settings
        </NavLink>
      </div>
    </aside>
  );
}
