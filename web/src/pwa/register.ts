import type { createBrowserRouter } from "react-router";
import { registerSW } from "virtual:pwa-register";
import { create } from "zustand";

/** A new service worker is waiting; `apply` activates it and reloads. */
export const useUpdate = create<{ apply: (() => void) | null }>()(() => ({ apply: null }));

/**
 * Registers the service worker (production builds only) and follows notification taps: the
 * worker posts `{ type: "open", url }` to an open window, which navigates in place.
 */
export function registerServiceWorker(router: ReturnType<typeof createBrowserRouter>): void {
  if (!("serviceWorker" in navigator)) return;

  navigator.serviceWorker.addEventListener("message", (event: MessageEvent<unknown>) => {
    const data = event.data;
    if (typeof data === "object" && data !== null && "type" in data && data.type === "open" && "url" in data) {
      if (typeof data.url === "string") void router.navigate(data.url);
    }
  });

  if (!import.meta.env.PROD) return;
  const update = registerSW({
    onNeedRefresh: () => useUpdate.setState({ apply: () => void update(true) }),
  });
}
