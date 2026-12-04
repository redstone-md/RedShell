import { createContext, use } from "react";
import { useQuery } from "@tanstack/react-query";
import type { Api } from "./client";
import { ApiRequestError } from "./http";

export const ApiContext = createContext<Api | null>(null);

export function useApi(): Api {
  const api = use(ApiContext);
  if (!api) throw new Error("useApi needs an ApiContext provider");
  return api;
}

export const keys = {
  info: ["info"],
  me: ["me"],
  account: ["account"],
  sessions: ["sessions"],
  approvals: ["approvals"],
  profiles: ["profiles"],
  folders: (path: string) => ["folders", path],
  hosts: ["hosts"],
  passkeys: ["passkeys"],
  devices: ["devices"],
  browsers: ["browsers"],
  pairing: (code: string) => ["pairing", code],
  push: ["push"],
} as const;

/** Server info: open to everyone, needed before sign-in. */
export function useInfo() {
  const api = useApi();
  return useQuery({ queryKey: keys.info, queryFn: api.info, staleTime: 5 * 60_000 });
}

/** The signed-in user, or `null` when signed out. */
export function useMe() {
  const api = useApi();
  return useQuery({
    queryKey: keys.me,
    queryFn: async () => {
      try {
        return await api.auth.me();
      } catch (error) {
        if (error instanceof ApiRequestError && error.status === 401) return null;
        throw error;
      }
    },
    staleTime: Infinity,
  });
}

/**
 * The session list; the WebSocket keeps it current (src/state/live.ts), so it never goes stale.
 * A failure is shown after one retry a second later, not after the default backoff.
 */
export function useSessions() {
  const api = useApi();
  return useQuery({ queryKey: keys.sessions, queryFn: api.sessions.list, staleTime: Infinity, retry: 1, retryDelay: 1000 });
}

/** Approvals waiting for an answer, kept current by the WebSocket like the sessions. */
export function useApprovals() {
  const api = useApi();
  return useQuery({ queryKey: keys.approvals, queryFn: api.approvals.list, staleTime: Infinity });
}

/** The account: passkey-only sign-in, how many passkeys, and whether the server offers them. */
export function useAccount() {
  const api = useApi();
  return useQuery({ queryKey: keys.account, queryFn: api.account.get });
}

export function usePasskeys() {
  const api = useApi();
  return useQuery({ queryKey: keys.passkeys, queryFn: api.passkeys.list });
}

export function useDevices() {
  const api = useApi();
  return useQuery({ queryKey: keys.devices, queryFn: api.account.devices });
}

export function useBrowsers() {
  const api = useApi();
  return useQuery({ queryKey: keys.browsers, queryFn: api.account.browsers });
}

export function useProfiles() {
  const api = useApi();
  return useQuery({ queryKey: keys.profiles, queryFn: api.profiles, staleTime: 60_000 });
}

/** The subfolders of a folder on the server: absolute, or `~` and below (the server user's home). */
export function useFolders(path: string) {
  const api = useApi();
  return useQuery({
    queryKey: keys.folders(path),
    queryFn: () => api.folders(path),
    enabled: path.startsWith("/") || path === "~" || path.startsWith("~/"),
    staleTime: 30_000,
  });
}

/** The server's `[[ssh.hosts]]`, then the hosts only in its `~/.ssh/config`. */
export function useHosts() {
  const api = useApi();
  return useQuery({ queryKey: keys.hosts, queryFn: api.hosts.list });
}
