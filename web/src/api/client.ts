import type {
  AuthenticationResponseJSON,
  PublicKeyCredentialCreationOptionsJSON,
  PublicKeyCredentialRequestOptionsJSON,
  RegistrationResponseJSON,
} from "@simplewebauthn/browser";
import { createHttp, type FetchFn } from "./http";
import { createPendingApi } from "./pending/client";
import { Connection, type SocketFactory } from "./socket";
import type {
  Approval,
  ApprovalAnswer,
  BrowserSession,
  ChangePasswordRequest,
  CreateSessionRequest,
  Device,
  FolderListing,
  Profile,
  RenameSessionRequest,
  ServerInfo,
  SessionInfo,
  SetupRequest,
  SignInRequest,
  SignInResponse,
  User,
} from "./types";

/** The platform side of a WebAuthn ceremony (the system passkey sheet). */
export interface WebAuthn {
  /** `autofill` runs it as conditional mediation: the passkey appears in the username field's suggestions. */
  authenticate(options: PublicKeyCredentialRequestOptionsJSON, autofill: boolean): Promise<AuthenticationResponseJSON>;
  register(options: PublicKeyCredentialCreationOptionsJSON): Promise<RegistrationResponseJSON>;
  supportsAutofill(): Promise<boolean>;
  /** Stops a ceremony in flight, such as the autofill one when the sign-in screen goes away. */
  cancel(): void;
}

/** Everything the API needs from the outside world; the mock backend provides its own. */
export interface Transport {
  fetch: FetchFn;
  createSocket: SocketFactory;
  socketUrl: string;
  /** The server's host as people know it (`pi.tail9c2.ts.net`). */
  host: string;
  webauthn: WebAuthn;
}

const enc = encodeURIComponent;

/**
 * The typed client of redshell-server (docs/REMOTE.md): REST under `/api` and the one
 * WebSocket. Every call the PWA makes is listed here; the calls of the next server phase are
 * in ./pending/client.ts and spread in at the end.
 */
export function createApi(transport: Transport, onUnauthorized: () => void) {
  const http = createHttp(transport.fetch, onUnauthorized);
  const connection = new Connection(transport.socketUrl, transport.createSocket);

  return {
    connection,
    webauthn: transport.webauthn,
    host: transport.host,

    info: () => http.get<ServerInfo>("/api/auth/info"),

    auth: {
      me: () => http.get<User>("/api/auth/me"),
      signIn: (body: SignInRequest) => http.post<SignInResponse>("/api/auth/sign-in", body),
      signOut: () => http.post<unknown>("/api/auth/sign-out"),
      setup: (body: SetupRequest) => http.post<SignInResponse>("/api/setup", body),
    },

    account: {
      changePassword: (body: ChangePasswordRequest) => http.post<unknown>("/api/account/password", body),
      devices: () => http.get<Device[]>("/api/account/devices"),
      revokeDevice: (id: number) => http.delete<unknown>(`/api/account/devices/${id}`),
      browsers: () => http.get<BrowserSession[]>("/api/account/sessions"),
      revokeBrowser: (id: number) => http.delete<unknown>(`/api/account/sessions/${id}`),
    },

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

    ...createPendingApi(http),
  };
}

export type Api = ReturnType<typeof createApi>;
