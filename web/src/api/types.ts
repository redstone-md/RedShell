// The wire types of redshell-server. Everything the server serves today is generated from
// crates/redshell-protocol into src/protocol/ (never edit those files); what the PWA needs from
// the next server phase (passkeys, pairing, push, SSH hosts) is in ./pending/types.ts.

export type * from "../protocol";
export type { JsonValue } from "../protocol/serde_json/JsonValue";
export type * from "./pending/types";
