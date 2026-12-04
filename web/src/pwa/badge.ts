import { useEffect } from "react";
import { useApprovals, useSessions } from "../api/queries";
import { groupInbox } from "../lib/sessions";

/** The home-screen icon's badge: the Needs you count, cleared at zero, where supported. */
export function useAppBadge(): void {
  const sessions = useSessions();
  const approvals = useApprovals();
  const count = groupInbox(sessions.data ?? [], approvals.data ?? []).needsYou.length;
  useEffect(() => {
    if (!("setAppBadge" in navigator)) return;
    const done = count > 0 ? navigator.setAppBadge(count) : navigator.clearAppBadge();
    done.catch(() => undefined);
  }, [count]);
}
