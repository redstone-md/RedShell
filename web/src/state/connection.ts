import { create } from "zustand";
import type { Connection, ConnectionStatus } from "../api/socket";

/** How long a drop has to last before the UI says "Reconnecting…", so blips never flash it. */
export const STALE_AFTER_MS = 1000;

interface ConnectionState {
  status: ConnectionStatus;
  /** Disconnected for longer than `STALE_AFTER_MS`: show the strip, dim the rows, freeze times. */
  stale: boolean;
  online: boolean;
}

export const useConnection = create<ConnectionState>()(() => ({
  status: "closed",
  stale: false,
  online: typeof navigator === "undefined" ? true : navigator.onLine,
}));

/**
 * Mirrors the connection into the store, and retries at once when the network or the app
 * comes back. Returns the unsubscribe.
 */
export function bindConnection(connection: Connection): () => void {
  let staleTimer: ReturnType<typeof setTimeout> | undefined;

  const offStatus = connection.onStatus((status) => {
    clearTimeout(staleTimer);
    if (status === "reconnecting") {
      useConnection.setState({ status });
      staleTimer = setTimeout(() => useConnection.setState({ stale: true }), STALE_AFTER_MS);
    } else {
      useConnection.setState({ status, stale: false });
    }
  });

  const online = () => {
    useConnection.setState({ online: true });
    connection.retryNow();
  };
  const offline = () => useConnection.setState({ online: false });
  const visible = () => {
    if (document.visibilityState === "visible") connection.retryNow();
  };
  window.addEventListener("online", online);
  window.addEventListener("offline", offline);
  document.addEventListener("visibilitychange", visible);

  return () => {
    clearTimeout(staleTimer);
    offStatus();
    window.removeEventListener("online", online);
    window.removeEventListener("offline", offline);
    document.removeEventListener("visibilitychange", visible);
  };
}
