import { useMutation, useQueryClient } from "@tanstack/react-query";
import { keys, useApi } from "../../api/queries";
import type { User } from "../../api/types";
import { describeDevice } from "../../lib/platform";

/** The user closed the system passkey sheet: that is their decision, not an error. */
export function isUserCancel(error: unknown): boolean {
  return error instanceof Error && (error.name === "NotAllowedError" || error.name === "AbortError");
}

/**
 * Sign in with a discoverable passkey. With `autofill`, the ceremony waits on the username
 * field's suggestions (conditional mediation) instead of opening the system sheet.
 */
export function usePasskeySignIn(onSignedIn: (user: User) => void) {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (autofill: boolean) => {
      const { ceremony, options } = await api.passkeys.signInBegin();
      const credential = await api.webauthn.authenticate(options, autofill);
      return api.passkeys.signInFinish({ ceremony, credential });
    },
    onSuccess: ({ user }) => {
      client.setQueryData(keys.me, user);
      onSignedIn(user);
    },
  });
}

/** Adds a passkey named after this device; it can be renamed in Settings. */
export function useAddPasskey() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async () => {
      const { ceremony, options } = await api.passkeys.registerBegin();
      const credential = await api.webauthn.register(options);
      return api.passkeys.registerFinish({ ceremony, credential, name: describeDevice(navigator.userAgent) });
    },
    onSuccess: () => Promise.all([
      client.invalidateQueries({ queryKey: keys.passkeys }),
      client.invalidateQueries({ queryKey: keys.account }),
    ]),
  });
}
