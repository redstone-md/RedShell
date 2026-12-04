import {
  browserSupportsWebAuthnAutofill,
  type PublicKeyCredentialCreationOptionsJSON,
  type PublicKeyCredentialRequestOptionsJSON,
  startAuthentication,
  startRegistration,
  WebAuthnAbortService,
} from "@simplewebauthn/browser";
import { browserWebPush } from "../pwa/browserPush";
import type { Transport } from "./client";
import type { JsonValue } from "./types";

function isObject(value: JsonValue): value is { [key in string]: JsonValue } {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

/**
 * The `publicKey` member of a `PasskeyChallenge`'s options: webauthn-rs sends
 * `{publicKey: {…}}` with binary fields in base64url, which is the JSON form SimpleWebAuthn takes.
 */
const publicKey = (options: JsonValue) => (isObject(options) ? options.publicKey : undefined);

function isRequestOptions(value: unknown): value is PublicKeyCredentialRequestOptionsJSON {
  return typeof value === "object" && value !== null && "challenge" in value && typeof value.challenge === "string";
}

function isCreationOptions(value: unknown): value is PublicKeyCredentialCreationOptionsJSON {
  return (
    isRequestOptions(value) &&
    "rp" in value &&
    "pubKeyCredParams" in value &&
    "user" in value &&
    typeof value.user === "object" &&
    value.user !== null &&
    "id" in value.user &&
    typeof value.user.id === "string"
  );
}

/** The real outside world: the page's origin, its WebSocket and the platform's passkeys. */
export function browserTransport(): Transport {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  return {
    fetch: (input, init) => fetch(input, init),
    createSocket: (url) => new WebSocket(url),
    socketUrl: `${scheme}//${location.host}/api/ws`,
    host: location.host,
    webPush: browserWebPush(),
    webauthn: {
      authenticate: (options, autofill) => {
        const optionsJSON = publicKey(options);
        if (!isRequestOptions(optionsJSON)) throw new Error("The server sent no sign-in options");
        return startAuthentication({ optionsJSON, useBrowserAutofill: autofill });
      },
      register: (options) => {
        const optionsJSON = publicKey(options);
        if (!isCreationOptions(optionsJSON)) throw new Error("The server sent no registration options");
        return startRegistration({ optionsJSON });
      },
      supportsAutofill: browserSupportsWebAuthnAutofill,
      cancel: () => WebAuthnAbortService.cancelCeremony(),
    },
  };
}

const MOCK_KEY = "redshell:mock";

/**
 * The mock scenario for this tab, or `null` for the real server. `?mock` (or `?mock=<scenario>`)
 * switches it on and is remembered for the tab; `VITE_MOCK=1` switches it on for a whole build.
 */
function mockScenario(): string | null {
  const param = new URLSearchParams(location.search).get("mock");
  if (param !== null) {
    const scenario = param || "default";
    sessionStorage.setItem(MOCK_KEY, scenario);
    return scenario;
  }
  const remembered = sessionStorage.getItem(MOCK_KEY);
  if (remembered !== null) return remembered;
  return import.meta.env.VITE_MOCK === "1" ? "default" : null;
}

/** The transport the app runs on. The mock backend is a separate chunk, loaded only when asked for. */
export async function createTransport(): Promise<Transport> {
  const scenario = mockScenario();
  if (scenario === null) return browserTransport();
  const { createMockTransport } = await import("./mock");
  return createMockTransport(scenario);
}
