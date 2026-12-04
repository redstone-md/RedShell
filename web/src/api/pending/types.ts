// Types of the API the PWA expects from the next server phase: passkeys, passkey-only sign-in,
// browser pairing, Web Push and SSH hosts. redshell-server does not serve them yet, so these
// screens run against the mock backend; ./client.ts lists the calls. Same conventions as the
// generated protocol: snake_case, Unix-millisecond times.

import type {
  AuthenticationResponseJSON,
  PublicKeyCredentialCreationOptionsJSON,
  PublicKeyCredentialRequestOptionsJSON,
  RegistrationResponseJSON,
} from "@simplewebauthn/browser";

/** `GET /api/account`: account settings beyond `User`. */
export interface AccountSettings {
  passkey_only: boolean;
}

export interface Passkey {
  id: number;
  name: string;
  created_at: number;
  last_used_at: number | null;
}

/** A WebAuthn ceremony in flight: `options` go to the browser, `ceremony` comes back with its answer. */
export interface Ceremony<Options> {
  ceremony: string;
  options: Options;
}

export type PasskeySignInCeremony = Ceremony<PublicKeyCredentialRequestOptionsJSON>;
export type PasskeyRegistrationCeremony = Ceremony<PublicKeyCredentialCreationOptionsJSON>;

export interface PasskeySignInRequest {
  ceremony: string;
  credential: AuthenticationResponseJSON;
}

export interface PasskeyRegistrationRequest {
  ceremony: string;
  credential: RegistrationResponseJSON;
  name: string;
}

/** A desktop waiting for approval at `/pair`. */
export interface PairingRequest {
  code: string;
  device_name: string;
  /** "macOS", "Windows", "Linux". */
  platform: string;
  created_at: number;
}

export interface NotificationEvents {
  approvals: boolean;
  input: boolean;
  finished: boolean;
  failed: boolean;
}

/** `GET /api/push/key`. */
export interface PushKey {
  /** VAPID public key, base64url. */
  vapid_public_key: string;
}

export interface PushSubscriptionRequest {
  endpoint: string;
  keys: { p256dh: string; auth: string };
  events: NotificationEvents;
}

export interface SshHost {
  /** The `Host` alias; unique. */
  name: string;
  host: string;
  user: string | null;
  port: number | null;
  identity_file: string | null;
  jump_host: string | null;
  group: string | null;
  /** Hosts read from `~/.ssh/config` on the server are read-only. */
  origin: "redshell" | "ssh_config";
}
