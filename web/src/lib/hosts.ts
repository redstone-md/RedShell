import type { ForwardKind, PortForward, SshHost } from "../api/types";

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

export const FORWARD_KINDS = [
  { value: "local", label: "Local" },
  { value: "remote", label: "Remote" },
  { value: "dynamic", label: "SOCKS" },
] as const satisfies readonly { value: ForwardKind; label: string }[];

const endpoint = (host: string | undefined, port: number | undefined) =>
  host ? `${host}:${port ?? ""}` : String(port ?? "");

/** "8080 → db.internal:5432", "SOCKS 1080": a forward in ssh's terms, for one line of a list. */
export function describeForward(forward: PortForward): string {
  const bind = endpoint(forward.bind_address, forward.bind_port);
  if (forward.kind === "dynamic") return `SOCKS ${bind}`;
  const target = endpoint(forward.target_host, forward.target_port);
  return forward.kind === "local" ? `${bind} → ${target}` : `remote ${bind} → ${target}`;
}
