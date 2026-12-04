import type { AuthenticationResponseJSON, RegistrationResponseJSON } from "@simplewebauthn/browser";
import { createHttp, type FetchFn, type Http, type HttpHooks } from "./http";
import { Connection, type SocketFactory } from "./socket";
import type {
  Account,
  Approval,
  ApprovalAnswer,
  BrowserSession,
  ChangePasswordRequest,
  CreateSessionRequest,
  Device,
  FolderListing,
  JsonValue,
  PairingInfo,
  Passkey,
  PasskeyChallenge,
  PasskeySignInRequest,
  Profile,
  PushEndpoint,
  PushEventsRequest,
  PushKey,
  PushSubscribeRequest,
  PushSubscriptionInfo,
  ReauthRequest,
  ReauthResponse,
  RegisterPasskeyRequest,
  RenameSessionRequest,
  ServerInfo,
  SessionInfo,
  SetupRequest,
  SignInRequest,
  SignInResponse,
  SshHost,
  User,
} from "./types";

/**
 * The platform side of a WebAuthn ceremony (the system passkey sheet). It takes a
 * `PasskeyChallenge`'s `options` as the server sends them (`{publicKey: …}`).
 */
export interface WebAuthn {
  /** `autofill` runs it as conditional mediation: the passkey appears in the username field's suggestions. */
  authenticate(options: JsonValue, autofill: boolean): Promise<AuthenticationResponseJSON>;
  register(options: JsonValue): Promise<RegistrationResponseJSON>;
  supportsAutofill(): Promise<boolean>;
  /** Stops a ceremony in flight, such as the autofill one when the sign-in screen goes away. */
  cancel(): void;
}

/** Why this browser can't get notifications: iPhone outside the Home Screen, no Push API, or denied. */
export type PushBlocker = "install" | "unsupported" | "blocked";

/** This browser's side of Web Push: its permission and its subscription with its push service. */
export interface WebPush {
  blocker(): PushBlocker | null;
  /** The endpoint of its subscription, if it has one. */
  endpoint(): Promise<string | null>;
  /** Asks for permission; call it first thing in a tap, before any request, or the browser won't ask. */
  allow(): Promise<boolean>;
  /** Subscribes with the server's VAPID key, once allowed. */
  subscribe(vapidKey: string): Promise<Omit<PushSubscribeRequest, "events">>;
  /** Drops its subscription with the push service. */
  unsubscribe(): Promise<void>;
}

/** Everything the API needs from the outside world; the mock backend provides its own. */
export interface Transport {
  fetch: FetchFn;
  createSocket: SocketFactory;
  socketUrl: string;
  /** The server's host as people know it (`pi.tail9c2.ts.net`). */
  host: string;
  webauthn: WebAuthn;
  webPush: WebPush;
}

const enc = encodeURIComponent;

/** A ceremony's answer as the browser gives it, where the protocol only says JSON. */
type WithCredential<Request, Credential> = Omit<Request, "credential"> & { credential: Credential };

/** A re-authentication: the password, or the answer to a passkey challenge. */
export type ReauthBody =
  | Extract<ReauthRequest, { method: "password" }>
  | WithCredential<Extract<ReauthRequest, { method: "passkey" }>, AuthenticationResponseJSON>;

/** Signing in with a passkey, and the account's own passkeys. */
const passkeysApi = (http: Http) => ({
  /** Sign-in with a discoverable passkey: begin, then finish with the browser's answer. */
  signInBegin: () => http.post<PasskeyChallenge>("/api/auth/passkey/begin"),
  signInFinish: (body: WithCredential<PasskeySignInRequest, AuthenticationResponseJSON>) =>
    http.post<SignInResponse>("/api/auth/passkey/finish", body),
  list: () => http.get<Passkey[]>("/api/account/passkeys"),
  registerBegin: () => http.post<PasskeyChallenge>("/api/account/passkeys/begin"),
  registerFinish: (body: WithCredential<RegisterPasskeyRequest, RegistrationResponseJSON>) =>
    http.post<Passkey>("/api/account/passkeys/finish", body),
  rename: (id: number, name: string) => http.patch<Passkey>(`/api/account/passkeys/${id}`, { name }),
  /** Refused (409) for the last passkey while passkey-only sign-in is on. */
  remove: (id: number) => http.delete<unknown>(`/api/account/passkeys/${id}`),
});

/** Approving a desktop by the code it shows; the code is always one the user typed. */
const pairingApi = (http: Http) => ({
  /** 404 when the code is unknown or expired. */
  get: (code: string) => http.get<PairingInfo>(`/api/pair/${enc(code)}`),
  approve: (code: string) => http.post<PairingInfo>(`/api/pair/${enc(code)}/approve`),
  reject: (code: string) => http.post<PairingInfo>(`/api/pair/${enc(code)}/reject`),
});

/** The server's side of Web Push: its key, and the account's subscriptions. */
const pushApi = (http: Http) => ({
  key: () => http.get<PushKey>("/api/push/key"),
  list: () => http.get<PushSubscriptionInfo[]>("/api/push/subscriptions"),
  subscribe: (body: PushSubscribeRequest) => http.post<unknown>("/api/push/subscriptions", body),
  setEvents: (body: PushEventsRequest) => http.put<unknown>("/api/push/subscriptions", body),
  unsubscribe: (body: PushEndpoint) => http.delete<unknown>("/api/push/subscriptions", body),
  test: (body: PushEndpoint) => http.post<unknown>("/api/push/test", body),
});

/** The server's `[[ssh.hosts]]`. */
const hostsApi = (http: Http) => ({
  list: () => http.get<SshHost[]>("/api/hosts"),
  /** Adds `host`, or saves it over `previousName` (renaming it when the names differ). */
  save: (host: SshHost, previousName: string | null) =>
    previousName === null
      ? http.post<SshHost>("/api/hosts", host)
      : http.put<SshHost>(`/api/hosts/${enc(previousName)}`, host),
  remove: (name: string) => http.delete<unknown>(`/api/hosts/${enc(name)}`),
});

/**
 * The typed client of redshell-server (docs/REMOTE.md): REST under `/api` and the one
 * WebSocket. Every call the PWA makes is listed here.
 */
export function createApi(transport: Transport, hooks: HttpHooks) {
  const http = createHttp(transport.fetch, hooks);
  const connection = new Connection(transport.socketUrl, transport.createSocket);

  return {
    connection,
    webauthn: transport.webauthn,
    webPush: transport.webPush,
    host: transport.host,

    info: () => http.get<ServerInfo>("/api/auth/info"),

    auth: {
      me: () => http.get<User>("/api/auth/me"),
      signIn: (body: SignInRequest) => http.post<SignInResponse>("/api/auth/sign-in", body),
      signOut: () => http.post<unknown>("/api/auth/sign-out"),
      setup: (body: SetupRequest) => http.post<SignInResponse>("/api/setup", body),
      /** Confirms it's the user again, before a change that needs it; holds for five minutes. */
      reauth: (body: ReauthBody) => http.post<ReauthResponse>("/api/auth/reauth", body),
      /** A challenge for one of the user's passkeys to re-authenticate with; 409 when they have none. */
      reauthBegin: () => http.post<PasskeyChallenge>("/api/auth/reauth/passkey/begin"),
    },

    account: {
      get: () => http.get<Account>("/api/account"),
      /** Refused (409) when turning it on without a passkey. */
      setPasskeyOnly: (enabled: boolean) => http.put<Account>("/api/account/passkey-only", { enabled }),
      changePassword: (body: ChangePasswordRequest) => http.post<unknown>("/api/account/password", body),
      devices: () => http.get<Device[]>("/api/account/devices"),
      revokeDevice: (id: number) => http.delete<unknown>(`/api/account/devices/${id}`),
      browsers: () => http.get<BrowserSession[]>("/api/account/sessions"),
      revokeBrowser: (id: number) => http.delete<unknown>(`/api/account/sessions/${id}`),
    },

    passkeys: passkeysApi(http),
    pairing: pairingApi(http),
    push: pushApi(http),
    hosts: hostsApi(http),

    sessions: {
      list: () => http.get<SessionInfo[]>("/api/sessions"),
      create: (body: CreateSessionRequest) => http.post<SessionInfo>("/api/sessions", body),
      rename: (id: string, body: RenameSessionRequest) => http.patch<SessionInfo>(`/api/sessions/${enc(id)}`, body),
      kill: (id: string) => http.delete<unknown>(`/api/sessions/${enc(id)}`),
    },

    approvals: {
      list: () => http.get<Approval[]>("/api/approvals"),
      answer: (id: string, body: ApprovalAnswer) => http.post<unknown>(`/api/approvals/${enc(id)}`, body),
    },

    profiles: () => http.get<Profile[]>("/api/profiles"),

    /** Subfolders of an absolute folder on the server, for path completion. */
    folders: (path: string) => http.get<FolderListing>(`/api/fs/folders?path=${enc(path)}`),
  };
}

export type Api = ReturnType<typeof createApi>;
