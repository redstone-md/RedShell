import { useQueryClient } from "@tanstack/react-query";
import { lazy, Suspense, useEffect, ViewTransition } from "react";
import { matchPath, Navigate, Outlet, useLocation, useMatch } from "react-router";
import { Terminal } from "lucide-react";
import { keys, useApi, useMe } from "../api/queries";
import { Button } from "../components/Button";
import { EmptyState } from "../components/EmptyState";
import { BannerHost, UpdateToast } from "../components/Overlays";
import { Unreachable } from "../features/auth/Unreachable";
import { Inbox, Sidebar } from "../features/inbox/Inbox";
import { useWide, WIDE_QUERY } from "../lib/hooks";
import { NAV_BACK, NAV_FORWARD } from "../lib/nav";
import { useAppBadge } from "../pwa/badge";
import { bindConnection } from "../state/connection";
import { bindLive } from "../state/live";
import { useUi } from "../state/ui";

const NewSessionSheet = lazy(() => import("../features/new-session/NewSessionSheet"));

/**
 * A banner is for attention the screen doesn't already show: not on the inbox, not in the wide
 * layout (its sidebar is the inbox, always on screen), and not in the session itself.
 */
function wantsBanner(sessionId: string): boolean {
  const path = window.location.pathname;
  if (path === "/" || window.matchMedia(WIDE_QUERY).matches) return false;
  return matchPath("/s/:id", path)?.params.id !== sessionId;
}

/** Starts the WebSocket for a signed-in user and wires it into the stores; the one long-lived effect. */
function useLiveConnection() {
  const api = useApi();
  const client = useQueryClient();
  useEffect(() => {
    const offConnection = bindConnection(api.connection);
    const offLive = bindLive(api, client, wantsBanner);
    const offStatus = api.connection.onStatus((status) => {
      if (status === "unauthorized") client.setQueryData(keys.me, null);
    });
    api.connection.start();
    return () => {
      offStatus();
      offLive();
      offConnection();
      api.connection.stop();
    };
  }, [api, client]);
}

function SignedIn() {
  useLiveConnection();
  useAppBadge();
  const wide = useWide();
  const session = useMatch("/s/:id")?.params.id;
  const home = useMatch("/") !== null;
  const newSessionOpen = useUi((state) => state.newSessionOpen);
  return (
    <>
      {wide ? (
        <div className="flex h-dvh">
          <Sidebar selected={session} />
          <div className="relative min-w-0 flex-1 pr-(--safe-right)">
            <Outlet />
          </div>
        </div>
      ) : (
        // Phone navigation slides by the type useNav gives it; anything else changes in place.
        <ViewTransition default={{ [NAV_FORWARD]: NAV_FORWARD, [NAV_BACK]: NAV_BACK, default: "none" }}>
          <Outlet />
        </ViewTransition>
      )}
      {newSessionOpen && (
        <Suspense>
          <NewSessionSheet />
        </Suspense>
      )}
      {!home && !wide && <BannerHost />}
      {home && <UpdateToast />}
    </>
  );
}

/** Everything behind sign-in: redirects to /signin when signed out, keeping where the user was going. */
export function AppLayout() {
  const me = useMe();
  const location = useLocation();
  if (me.isPending) return null;
  if (me.isError) return <Unreachable onRetry={() => void me.refetch()} />;
  if (me.data === null) {
    const next = location.pathname === "/" ? "" : `?next=${encodeURIComponent(location.pathname)}`;
    return <Navigate to={`/signin${next}`} replace />;
  }
  return <SignedIn />;
}

/** `/`: the inbox on phones; in the wide layout the sidebar is the inbox, and the pane invites a pick. */
export function Home() {
  const wide = useWide();
  const openNewSession = useUi((state) => state.setNewSessionOpen);
  if (!wide) return <Inbox />;
  return (
    <div className="flex h-dvh items-center justify-center">
      <EmptyState icon={<Terminal />} title="No session open" body="Pick a session, or start a new one.">
        <Button variant="primary" onClick={() => openNewSession(true)}>
          New session
        </Button>
      </EmptyState>
    </div>
  );
}
