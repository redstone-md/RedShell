import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type SubmitEvent, useState } from "react";
import type { ReauthBody } from "../../api/client";
import { ApiRequestError, NetworkError, rateLimitMs } from "../../api/http";
import { keys, useAccount, useApi } from "../../api/queries";
import type { Account, ReauthResponse } from "../../api/types";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { PasswordField } from "../../components/Field";
import { InlineError } from "../../components/InlineError";
import { OrDivider } from "../../components/OrDivider";
import { PasskeyIcon } from "../../components/PasskeyIcon";
import { Spinner } from "../../components/Spinner";
import { isUserCancel } from "../../lib/cancel";
import { useCountdown } from "../../lib/hooks";
import { clock } from "../../lib/time";
import { settleReauth, useReauth } from "../../state/reauth";

type Method = ReauthBody["method"];

/** How the account can confirm it's the user: a passkey when it has one here, the password unless it is passkey-only. */
function methodsOf(account: Account | undefined): { passkey: boolean; password: boolean } {
  if (!account) return { passkey: false, password: true };
  return { passkey: account.passkeys > 0 && account.passkeys_available, password: !account.passkey_only };
}

const INTRO = {
  both: "Use a passkey or your password to make this change.",
  passkey: "Use a passkey to make this change.",
  password: "Enter your password to make this change.",
  neither: "This account signs in only with passkeys, and this server doesn't offer them without an https address.",
} as const;

/** What went wrong, in words; `null` for a cancel and for a rate limit, which counts down instead. */
function failure(error: Error | null, method: Method): string | null {
  if (!error || isUserCancel(error) || rateLimitMs(error) !== null) return null;
  if (error instanceof NetworkError) return "Couldn't reach the server. Try again.";
  if (!(error instanceof ApiRequestError)) return method === "passkey" ? "That passkey didn't work. Try again." : "Couldn't confirm it's you. Try again.";
  switch (error.code) {
    case "invalid_credentials":
      return method === "password" ? "The password is incorrect." : "That passkey wasn't accepted. Try another one.";
    case "passkey_required":
      return "This account signs in with a passkey.";
    case "conflict":
      return "This account has no passkeys. Use your password.";
    default:
      return "Couldn't confirm it's you. Try again.";
  }
}

/**
 * "Confirm it's you" (docs/REMOTE.md, security model): a passkey or the password again, before
 * a change that needs a recent re-authentication. It is a centred dialog, so it opens over the
 * confirmation that asked for the change; the change goes through on its own once confirmed.
 */
function ConfirmIdentityDialog() {
  const api = useApi();
  const client = useQueryClient();
  const account = useAccount();
  const [password, setPassword] = useState("");
  const { remaining, start: block } = useCountdown();
  const methods = methodsOf(account.data);

  const confirmed = ({ reauth_expires_at }: ReauthResponse) => {
    client.setQueryData<Account>(keys.account, (current) => current && { ...current, reauth_expires_at });
    settleReauth(true);
  };
  const onError = (error: Error) => {
    const wait = rateLimitMs(error);
    if (wait !== null) block(wait);
    // Passkey-only was turned on elsewhere: the password field goes.
    if (error instanceof ApiRequestError && error.code === "passkey_required") void client.invalidateQueries({ queryKey: keys.account });
  };
  const withPassword = useMutation({ mutationFn: () => api.auth.reauth({ method: "password", password }), onSuccess: confirmed, onError });
  const withPasskey = useMutation({
    mutationFn: async () => {
      const { ceremony, options } = await api.auth.reauthBegin();
      const credential = await api.webauthn.authenticate(options, false);
      return api.auth.reauth({ method: "passkey", ceremony, credential });
    },
    onSuccess: confirmed,
    onError,
  });

  const busy = withPassword.isPending || withPasskey.isPending;
  const blocked = remaining > 0;
  const message = (mutation: typeof withPassword, method: Method) =>
    blocked && rateLimitMs(mutation.error) !== null ? `Too many attempts. Try again in ${clock(remaining)}.` : failure(mutation.error, method);
  const passkeyError = message(withPasskey, "passkey");
  const passwordError = message(withPassword, "password");

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    if (password && !busy && !blocked) withPassword.mutate();
  };
  const cancel = () => {
    api.webauthn.cancel();
    settleReauth(false);
  };

  const intro = methods.passkey ? (methods.password ? INTRO.both : INTRO.passkey) : methods.password ? INTRO.password : INTRO.neither;

  return (
    <Dialog title="Confirm it's you" onClose={cancel}>
      {account.isPending ? (
        <div className="flex justify-center py-6">
          <Spinner label="Loading" />
        </div>
      ) : (
        <>
          <p className="text-body text-muted-foreground">{intro}</p>
          {methods.passkey && (
            <>
              <Button
                variant="primary"
                size="large"
                className="mt-2"
                keepLabel
                icon={<PasskeyIcon />}
                pending={withPasskey.isPending}
                disabled={blocked || withPassword.isPending}
                onClick={() => withPasskey.mutate()}
              >
                Use a passkey
              </Button>
              {passkeyError && (
                <InlineError alert>
                  <span className="tabular">{passkeyError}</span>
                </InlineError>
              )}
            </>
          )}
          {methods.passkey && methods.password && <OrDivider className="my-2" />}
          <form className="flex flex-col gap-3" onSubmit={onSubmit}>
            {methods.password && (
              <PasswordField
                label="Password"
                name="password"
                autoComplete="current-password"
                autoFocus={!methods.passkey}
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                error={passwordError ? <span className="tabular">{passwordError}</span> : undefined}
                required
              />
            )}
            <div className={methods.password ? "mt-1 grid grid-cols-2 gap-2" : "mt-1 grid"}>
              <Button onClick={cancel}>Cancel</Button>
              {methods.password && (
                <Button type="submit" variant={methods.passkey ? "secondary" : "primary"} pending={withPassword.isPending} disabled={blocked || withPasskey.isPending}>
                  Continue
                </Button>
              )}
            </div>
          </form>
        </>
      )}
    </Dialog>
  );
}

/** Shows "Confirm it's you" while a change waits for it (src/state/reauth.ts). */
export function ConfirmIdentityHost() {
  const asking = useReauth((state) => state.pending !== null);
  return asking ? <ConfirmIdentityDialog /> : null;
}
