import {
  browserSupportsWebAuthnAutofill,
  startAuthentication,
  startRegistration,
  WebAuthnAbortService,
} from "@simplewebauthn/browser";
import type { Transport } from "./client";

/** The real outside world: the page's origin, its WebSocket and the platform's passkeys. */
export function browserTransport(): Transport {
  const scheme = location.protocol === "https:" ? "wss:" : "ws:";
  return {
    fetch: (input, init) => fetch(input, init),
    createSocket: (url) => new WebSocket(url),
    socketUrl: `${scheme}//${location.host}/api/ws`,
    host: location.host,
    webauthn: {
      authenticate: (optionsJSON, autofill) => startAuthentication({ optionsJSON, useBrowserAutofill: autofill }),
      register: (optionsJSON) => startRegistration({ optionsJSON }),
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
