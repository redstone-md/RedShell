import type { SshHost } from "../api/types";

/** "deploy@10.0.4.12", or the bare host without a user. */
export const address = (host: SshHost) => (host.user ? `${host.user}@${host.host}` : host.host);
