import type { QueryClient } from "@tanstack/react-query";
import { create } from "zustand";
import type { Api } from "../api/client";
import { keys } from "../api/queries";
import type { Approval, ApprovalOutcome, SessionInfo } from "../api/types";
import { agentIdentity, sessionTitle } from "../lib/sessions";
import { useUi } from "./ui";

/** How approvals that left the queue ended, for "Allowed on MacBook" and "Timed out". */
export interface Resolution {
  outcome: ApprovalOutcome;
  /** A device's name, `browser` or `terminal`; `null` when it timed out or the session ended. */
  answeredBy: string | null;
}

export const useResolutions = create<Record<string, Resolution>>()(() => ({}));

function upsert(list: SessionInfo[] | undefined, session: SessionInfo): SessionInfo[] {
  if (!list) return [session];
  const index = list.findIndex((s) => s.id === session.id);
  if (index === -1) return [...list, session];
  return list.map((s, i) => (i === index ? session : s));
}

/** "Claude in aurora needs approval". */
function arrivalText(session: SessionInfo | undefined, what: string): string {
  if (!session) return `A session ${what}`;
  const who = session.agent ? agentIdentity(session.agent, session.profile_name).short : sessionTitle(session);
  return `${who} in ${sessionTitle(session)} ${what}`;
}

/**
 * Feeds the WebSocket into the Query cache: the session list and approvals are replaced on every
 * (re)subscribe and patched by each update. Attention that arrives raises a banner where
 * `wantsBanner` says so (not on the inbox, not in that session); every arrival is announced to
 * screen readers.
 */
export function bindLive(api: Api, client: QueryClient, wantsBanner: (sessionId: string) => boolean): () => void {
  const findSession = (id: string) => client.getQueryData<SessionInfo[]>(keys.sessions)?.find((s) => s.id === id);
  const ui = () => useUi.getState();

  const attention = (sessionId: string, what: string) => {
    const session = findSession(sessionId);
    ui().announce(arrivalText(session, what));
    if (!session || !wantsBanner(sessionId)) return;
    const who = session.agent ? agentIdentity(session.agent, session.profile_name).short : sessionTitle(session);
    ui().showBanner({ session: sessionId, agent: session.agent, title: `${who} ${what}`, sessionTitle: sessionTitle(session) });
  };

  return api.connection.onMessage((message) => {
    switch (message.type) {
      case "sessions":
        client.setQueryData(keys.sessions, message.sessions);
        break;
      case "session_updated":
      case "attached":
        client.setQueryData<SessionInfo[]>(keys.sessions, (list) => upsert(list, message.session));
        break;
      case "session_removed":
        client.setQueryData<SessionInfo[]>(keys.sessions, (list) => list?.filter((s) => s.id !== message.id));
        break;
      case "approvals":
        client.setQueryData(keys.approvals, message.approvals);
        break;
      case "approval_requested":
        client.setQueryData<Approval[]>(keys.approvals, (list = []) => [
          ...list.filter((a) => a.id !== message.approval.id),
          message.approval,
        ]);
        attention(message.approval.session, "needs approval");
        break;
      case "approval_resolved":
        useResolutions.setState({ [message.id]: { outcome: message.outcome, answeredBy: message.answered_by } });
        client.setQueryData<Approval[]>(keys.approvals, (list) => list?.filter((a) => a.id !== message.id));
        break;
      case "event":
        if (message.event.kind === "needs_input") attention(message.event.session, "is waiting for you");
        break;
      default:
        break;
    }
  });
}
