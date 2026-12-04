import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Api, PushBlocker } from "../api/client";
import { keys, useApi } from "../api/queries";
import type { PushEventsRequest, PushSubscriptionInfo } from "../api/types";

/**
 * `on`: this browser is subscribed on the server. `off`: permission not asked yet, or no
 * subscription the server knows. `blocked`: the user denied it. `install`: iPhone Safari outside
 * the Home Screen app. `unsupported`: no Push API at all.
 */
export type PushState = "on" | "off" | PushBlocker;

export interface PushStatus {
  state: PushState;
  /** This browser's subscription while `on`: what it is sent. */
  current: PushSubscriptionInfo | null;
  /** The account's other browsers that get notifications. */
  others: PushSubscriptionInfo[];
}

/**
 * The server's list decides "on": it drops a browser's subscription when that browser signs out,
 * while the browser keeps its own.
 */
async function pushStatus(api: Api): Promise<PushStatus> {
  const subscriptions = await api.push.list();
  const others = subscriptions.filter((sub) => !sub.current);
  const blocker = api.webPush.blocker();
  if (blocker) return { state: blocker, current: null, others };
  const endpoint = await api.webPush.endpoint();
  const current = subscriptions.find((sub) => sub.current && sub.endpoint === endpoint) ?? null;
  return { state: current ? "on" : "off", current, others };
}

export function usePushStatus() {
  const api = useApi();
  return useQuery({ queryKey: keys.push, queryFn: () => pushStatus(api) });
}

/**
 * Turns push on from a tap (Settings, setup): the browser asks for permission there and then,
 * and the server sends this browser every kind of event until the switches narrow it.
 */
export function useEnablePush() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async () => {
      if (!(await api.webPush.allow())) return;
      const { vapid_public_key: vapidKey } = await api.push.key();
      await api.push.subscribe(await api.webPush.subscribe(vapidKey));
    },
    onSettled: () => client.invalidateQueries({ queryKey: keys.push }),
  });
}

/** Stops notifications to `endpoint`: this browser's (and then unsubscribes it too) or another's. */
export function useUnsubscribe() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (endpoint: string) => {
      await api.push.unsubscribe({ endpoint });
      if ((await api.webPush.endpoint()) === endpoint) await api.webPush.unsubscribe();
    },
    onSettled: () => client.invalidateQueries({ queryKey: keys.push }),
  });
}

/** What this browser's subscription is sent, changed on the server one switch at a time. */
export function useSetEvents() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (request: PushEventsRequest) => api.push.setEvents(request),
    onMutate: ({ events }) => {
      client.setQueryData<PushStatus>(keys.push, (status) =>
        status?.current ? { ...status, current: { ...status.current, events } } : status,
      );
    },
    onError: () => client.invalidateQueries({ queryKey: keys.push }),
  });
}

export function useTestPush() {
  const api = useApi();
  return useMutation({ mutationFn: (endpoint: string) => api.push.test({ endpoint }) });
}
