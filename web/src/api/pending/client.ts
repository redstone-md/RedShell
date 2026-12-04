// Calls of the next server phase, kept apart from what redshell-server serves today
// (../client.ts) so they can be wired, or adjusted, in one place when the server side lands.
// Until then the mock backend answers them.

import type { Http } from "../http";
import type {
  AccountSettings,
  NotificationEvents,
  PairingRequest,
  Passkey,
  PasskeyRegistrationCeremony,
  PasskeyRegistrationRequest,
  PasskeySignInCeremony,
  PasskeySignInRequest,
  PushKey,
  PushSubscriptionRequest,
  SshHost,
} from "./types";
import type { SignInResponse } from "../types";

const enc = encodeURIComponent;

export function createPendingApi(http: Http) {
  return {
    passkeys: {
      /** Sign-in with a discoverable passkey: begin, then finish with the browser's answer. */
      signInBegin: () => http.post<PasskeySignInCeremony>("/api/auth/passkey/begin"),
      signInFinish: (body: PasskeySignInRequest) => http.post<SignInResponse>("/api/auth/passkey/finish", body),
      list: () => http.get<Passkey[]>("/api/account/passkeys"),
      registerBegin: () => http.post<PasskeyRegistrationCeremony>("/api/account/passkeys/begin"),
      registerFinish: (body: PasskeyRegistrationRequest) => http.post<Passkey>("/api/account/passkeys/finish", body),
      rename: (id: number, name: string) => http.patch<Passkey>(`/api/account/passkeys/${id}`, { name }),
      remove: (id: number) => http.delete<null>(`/api/account/passkeys/${id}`),
    },

    accountSettings: {
      get: () => http.get<AccountSettings>("/api/account"),
      /** Refused (409) when turning it on without a passkey. */
      setPasskeyOnly: (enabled: boolean) => http.put<AccountSettings>("/api/account/passkey-only", { enabled }),
    },

    pairing: {
      /** 404 when the code is unknown or expired. */
      get: (code: string) => http.get<PairingRequest>(`/api/pair/${enc(code)}`),
      approve: (code: string) => http.post<null>(`/api/pair/${enc(code)}/approve`),
    },

    push: {
      key: () => http.get<PushKey>("/api/push/key"),
      subscribe: (body: PushSubscriptionRequest) => http.post<null>("/api/push/subscriptions", body),
      unsubscribe: (endpoint: string) => http.delete<null>("/api/push/subscriptions", { endpoint }),
      setEvents: (endpoint: string, events: NotificationEvents) =>
        http.put<null>("/api/push/subscriptions", { endpoint, events }),
      test: (endpoint: string) => http.post<null>("/api/push/test", { endpoint }),
    },

    hosts: {
      list: () => http.get<SshHost[]>("/api/hosts"),
      save: (host: SshHost, previousName: string | null) =>
        previousName === null
          ? http.post<SshHost>("/api/hosts", host)
          : http.put<SshHost>(`/api/hosts/${enc(previousName)}`, host),
      remove: (name: string) => http.delete<null>(`/api/hosts/${enc(name)}`),
    },
  };
}
