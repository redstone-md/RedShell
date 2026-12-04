import type { WebPush } from "../api/client";
import { needsInstallForPush, pushSupported } from "../lib/platform";

/** The VAPID key as the bytes `PushManager.subscribe` wants. */
function keyBytes(base64url: string): Uint8Array<ArrayBuffer> {
  const base64 = base64url.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(base64url.length / 4) * 4, "=");
  return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
}

const keyOf = (sub: PushSubscription, name: PushEncryptionKeyName) => {
  const key = sub.getKey(name);
  return key ? btoa(String.fromCharCode(...new Uint8Array(key))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : "";
};

async function current(): Promise<PushSubscription | null> {
  const registration = await navigator.serviceWorker.getRegistration();
  return (await registration?.pushManager.getSubscription()) ?? null;
}

/** Web Push through this browser's service worker and push service. */
export function browserWebPush(): WebPush {
  return {
    blocker: () => {
      if (needsInstallForPush()) return "install";
      if (!pushSupported()) return "unsupported";
      return Notification.permission === "denied" ? "blocked" : null;
    },
    endpoint: async () => (await current())?.endpoint ?? null,
    allow: async () => (await Notification.requestPermission()) === "granted",
    subscribe: async (vapidKey) => {
      const registration = await navigator.serviceWorker.getRegistration();
      if (!registration) throw new Error("No service worker");
      const sub =
        (await registration.pushManager.getSubscription()) ??
        (await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(vapidKey) }));
      return { endpoint: sub.endpoint, keys: { p256dh: keyOf(sub, "p256dh"), auth: keyOf(sub, "auth") } };
    },
    unsubscribe: async () => {
      await (await current())?.unsubscribe();
    },
  };
}
