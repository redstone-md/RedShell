// The service worker: the app shell, fonts and icons offline, and push notifications.
// `/api/*` is never cached: sessions are live, and a stale answer is worse than none.

import { cleanupOutdatedCaches, createHandlerBoundToURL, precacheAndRoute } from "workbox-precaching";
import { NavigationRoute, registerRoute } from "workbox-routing";
import type { PushPayload } from "./protocol";

declare const self: ServiceWorkerGlobalScope;

precacheAndRoute(self.__WB_MANIFEST);
cleanupOutdatedCaches();
registerRoute(new NavigationRoute(createHandlerBoundToURL("/index.html"), { denylist: [/^\/api\//] }));

// A new version waits until the page asks it to take over ("A new version is ready" → Reload).
self.addEventListener("message", (event: ExtendableMessageEvent) => {
  if (event.data === "skip-waiting") void self.skipWaiting();
});

/** What redshell-server pushes (docs/design/remote-pwa-visual.md §4.9); a test message has no session. */
function isPushPayload(value: unknown): value is PushPayload {
  return (
    typeof value === "object" &&
    value !== null &&
    "title" in value &&
    typeof value.title === "string" &&
    "tag" in value &&
    typeof value.tag === "string" &&
    "url" in value &&
    typeof value.url === "string"
  );
}

/** Where a tap leads: the session's `/s/<id>`, or the inbox. Only paths of this app. */
function target(payload: PushPayload): string {
  if (payload.session) return `/s/${encodeURIComponent(payload.session)}`;
  return payload.url.startsWith("/") && !payload.url.startsWith("//") ? payload.url : "/";
}

self.addEventListener("push", (event: PushEvent) => {
  const payload: unknown = event.data?.json();
  if (!isPushPayload(payload)) return;
  // `renotify` is missing from the DOM typings of NotificationOptions.
  const options: NotificationOptions & { renotify: boolean } = {
    body: payload.body,
    tag: payload.tag,
    icon: "/pwa-192.png",
    badge: "/badge-96.png",
    data: { url: target(payload) },
    renotify: payload.renotify,
  };
  event.waitUntil(self.registration.showNotification(payload.title, options));
});

self.addEventListener("notificationclick", (event: NotificationEvent) => {
  event.notification.close();
  const data: unknown = event.notification.data;
  const url =
    typeof data === "object" && data !== null && "url" in data && typeof data.url === "string" ? data.url : "/";
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
      const open = windows[0];
      if (open) {
        // The app navigates itself (src/pwa/register.ts), keeping its state and connection.
        open.postMessage({ type: "open", url });
        await open.focus();
        return;
      }
      await self.clients.openWindow(url);
    })(),
  );
});
