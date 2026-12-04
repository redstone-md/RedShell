// Binary WebSocket frames: a 2-byte big-endian channel number (from `attached`), then the
// terminal bytes. Mirrors `frame` / `unframe` in crates/redshell-protocol/src/ws.rs.

export function frame(channel: number, bytes: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(bytes.length + 2);
  out[0] = (channel >> 8) & 0xff;
  out[1] = channel & 0xff;
  out.set(bytes, 2);
  return out;
}

/** The channel and bytes of a frame; `null` when it is too short to carry a channel. */
export function unframe(data: ArrayBuffer | Uint8Array): { channel: number; bytes: Uint8Array } | null {
  const view = data instanceof Uint8Array ? data : new Uint8Array(data);
  if (view.length < 2) return null;
  const high = view[0] ?? 0;
  const low = view[1] ?? 0;
  return { channel: (high << 8) | low, bytes: view.subarray(2) };
}
