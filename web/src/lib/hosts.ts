import type { SshHost } from "../api/types";

/** "deploy@10.0.4.12", the bare address without a user, or the name of a `~/.ssh/config` alias. */
export function address(host: SshHost): string {
  const target = host.host || host.name;
  return host.user ? `${host.user}@${target}` : target;
}

/** A form field's text as an optional value: left out of the request when empty. */
export const optionalText = (text: string) => text.trim() || undefined;

/** A TCP port typed into a field, or `null` when it isn't one. */
export function parsePort(text: string): number | null {
  const port = Number(text.trim());
  return text.trim() !== "" && Number.isInteger(port) && port >= 1 && port <= 65535 ? port : null;
}
