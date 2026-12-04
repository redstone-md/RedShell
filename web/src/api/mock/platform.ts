// The browser's own side of the mock: a passkey sheet that always succeeds, and a push service
// that subscribes at once. The backend (./index.ts) keeps what the server would.

import type { AuthenticationResponseJSON, RegistrationResponseJSON } from "@simplewebauthn/browser";
import type { WebAuthn, WebPush } from "../client";

const delay = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));

/** The endpoint this browser has with its push service, in the scenarios where it is subscribed. */
export const MOCK_ENDPOINT = "https://web.push.apple.com/mock-this-device";

const fakeCredential = {
  id: "bW9jay1jcmVkZW50aWFs",
  rawId: "bW9jay1jcmVkZW50aWFs",
  type: "public-key",
  clientExtensionResults: {},
} as const;

export const mockWebAuthn: WebAuthn = {
  authenticate: async (): Promise<AuthenticationResponseJSON> => {
    await delay(900);
    return {
      ...fakeCredential,
      response: { clientDataJSON: "e30", authenticatorData: "AA", signature: "AA", userHandle: "dXNlci0x" },
    };
  },
  register: async (): Promise<RegistrationResponseJSON> => {
    await delay(900);
    return { ...fakeCredential, response: { clientDataJSON: "e30", attestationObject: "AA", transports: ["internal"] } };
  },
  supportsAutofill: () => Promise.resolve(false),
  cancel: () => undefined,
};

/** Push that is allowed at once; `subscribed` starts it with a subscription. */
export function mockWebPush(subscribed: boolean): WebPush {
  let endpoint = subscribed ? MOCK_ENDPOINT : null;
  return {
    blocker: () => null,
    endpoint: () => Promise.resolve(endpoint),
    allow: () => Promise.resolve(true),
    subscribe: () => {
      endpoint = MOCK_ENDPOINT;
      return Promise.resolve({ endpoint, keys: { p256dh: "BMock", auth: "mock" } });
    },
    unsubscribe: () => {
      endpoint = null;
      return Promise.resolve();
    },
  };
}
