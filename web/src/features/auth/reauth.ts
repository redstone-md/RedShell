import { useQueryClient } from "@tanstack/react-query";
import { keys, useApi } from "../../api/queries";
import type { Account } from "../../api/types";
import { askReauth, reauthHolds } from "../../state/reauth";

/**
 * Asks "Confirm it's you" up front when the last re-authentication has lapsed, before an action
 * that needs one and starts a passkey ceremony, so the ceremony isn't wasted. Settles at once
 * while it holds. Anything else that needs one is asked for when the server says so (src/api/http.ts).
 */
export function useEnsureReauth(): () => Promise<void> {
  const api = useApi();
  const client = useQueryClient();
  return async () => {
    if (reauthHolds(client.getQueryData<Account>(keys.account))) return;
    // The cached account may predate the sign-in, which counts.
    if (reauthHolds(await client.query({ queryKey: keys.account, queryFn: api.account.get }))) return;
    await askReauth();
  };
}
