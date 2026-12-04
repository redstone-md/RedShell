import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Api } from "../api/client";
import { useApi } from "../api/queries";
import type { NotificationEvents } from "../api/types";
import { needsInstallForPush, pushSupported } from "../lib/platform";
import { usePrefs } from "../state/prefs";

/**
 * `on`: subscribed. `off`: permission not asked yet, or granted without a subscription.
 * `blocked`: the user denied it. `install`: iPhone Safari outside the Home Screen app.
 * `unsupported`: no Push API at all.
 */
export type PushState = "on" | "off" | "blocked" | "install" | "unsupported";

const PUSH_KEY = ["push"] as const;

async function subscription(): Promise<PushSubscription | null> {
  const registration = await navigator.serviceWorker.getRegistration();
  return (await registration?.pushManager.getSubscription()) ?? null;
}

async function pushState(): Promise<PushState> {
  if (needsInstallForPush()) return "install";
  if (!pushSupported()) return "unsupported";
  if (Notification.permission === "denied") return "blocked";
  return (await subscription()) ? "on" : "off";
}

export function usePushState() {
  return useQuery({ queryKey: PUSH_KEY, queryFn: pushState });
}

/** The VAPID key as the bytes `PushManager.subscribe` wants. */
function keyBytes(base64url: string): Uint8Array<ArrayBuffer> {
  const base64 = base64url.replace(/-/g, "+").replace(/_/g, "/").padEnd(Math.ceil(base64url.length / 4) * 4, "=");
  return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
}

const keyOf = (sub: PushSubscription, name: PushEncryptionKeyName) => {
  const key = sub.getKey(name);
  return key ? btoa(String.fromCharCode(...new Uint8Array(key))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "") : "";
};

async function subscribe(api: Api, events: NotificationEvents): Promise<void> {
  // The permission prompt must come straight from the user's tap: it is the first thing here.
  const permission = await Notification.requestPermission();
  if (permission !== "granted") return;
  const { vapid_public_key: vapidKey } = await api.push.key();
  const registration = await navigator.serviceWorker.getRegistration();
  if (!registration) throw new Error("No service worker");
  const sub =
    (await registration.pushManager.getSubscription()) ??
    (await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(vapidKey) }));
  await api.push.subscribe({ endpoint: sub.endpoint, keys: { p256dh: keyOf(sub, "p256dh"), auth: keyOf(sub, "auth") }, events });
}

/** Turns push on from a tap (Settings, setup); the browser asks for permission there and then. */
export function useEnablePush() {
  const api = useApi();
  const client = useQueryClient();
  const events = usePrefs((prefs) => prefs.notify);
  return useMutation({
    mutationFn: () => subscribe(api, events),
    onSettled: () => client.invalidateQueries({ queryKey: PUSH_KEY }),
  });
}

export function useDisablePush() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async () => {
      const sub = await subscription();
      if (!sub) return;
      await api.push.unsubscribe(sub.endpoint);
      await sub.unsubscribe();
    },
    onSettled: () => client.invalidateQueries({ queryKey: PUSH_KEY }),
  });
}

/** Which events this device is notified of; kept locally and on the server's subscription. */
export function useNotifyEvents() {
  const api = useApi();
  const events = usePrefs((prefs) => prefs.notify);
  const setNotify = usePrefs((prefs) => prefs.setNotify);
  const update = useMutation({
    mutationFn: async (next: NotificationEvents) => {
      setNotify(next);
      const sub = await subscription();
      if (sub) await api.push.setEvents(sub.endpoint, next);
    },
  });
  return { events, set: (key: keyof NotificationEvents, on: boolean) => update.mutate({ ...events, [key]: on }) };
}

export function useTestPush() {
  const api = useApi();
  return useMutation({
    mutationFn: async () => {
      const sub = await subscription();
      if (!sub) throw new Error("Not subscribed");
      await api.push.test(sub.endpoint);
    },
  });
}
