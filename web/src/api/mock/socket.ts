import { frame } from "../framing";
import type { SocketLike } from "../socket";
import type { ClientMessage, ServerMessage } from "../types";

/** The mock server's end of a socket. */
export interface SocketHost {
  receive(socket: MockSocket, message: ClientMessage): void;
  disconnect(socket: MockSocket): void;
}

const encoder = new TextEncoder();

/** A WebSocket to the mock backend. Messages are delivered on later tasks, in order, like a real one. */
export class MockSocket implements SocketLike {
  binaryType: BinaryType = "blob";
  onopen: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  /** channel → session id */
  readonly channels = new Map<number, string>();
  private closed = false;
  private readonly host: SocketHost;

  constructor(host: SocketHost, refuse: boolean) {
    this.host = host;
    setTimeout(() => {
      if (refuse) this.close(1006);
      else this.onopen?.(new Event("open"));
    }, 80);
  }

  send(payload: string | Uint8Array<ArrayBuffer>): void {
    if (this.closed) return;
    if (typeof payload === "string") this.host.receive(this, JSON.parse(payload) as ClientMessage);
  }

  close(code = 1000): void {
    if (this.closed) return;
    this.closed = true;
    this.host.disconnect(this);
    setTimeout(() => this.onclose?.(new CloseEvent("close", { code })), 0);
  }

  deliver(message: ServerMessage): void {
    setTimeout(() => {
      if (!this.closed) this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
    }, 0);
  }

  deliverOutput(channel: number, output: string): void {
    const bytes = frame(channel, encoder.encode(output));
    setTimeout(() => {
      if (!this.closed) this.onmessage?.(new MessageEvent("message", { data: bytes.buffer }));
    }, 0);
  }
}
