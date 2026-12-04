/**
 * The longest values the server takes (docs/REMOTE.md). It answers a longer one with a 400, so
 * the fields stop at these instead.
 */
export const MAX_LENGTH = {
  sessionName: 100,
  passkeyName: 64,
  /** A host's name, address, user, jump host and group, and a forward's addresses and label. */
  hostName: 255,
  /** A host's identity file and startup command. */
  hostCommand: 4096,
  /** A port, at most 65535. */
  port: 5,
} as const;

/** The most entries a host's lists take, its port forwards among them. */
export const MAX_HOST_ENTRIES = 64;
