import { frame, unframe } from "./framing";
import type { ClientMessage, ServerMessage, Snapshot } from "./types";

/** The part of `WebSocket` the connection uses, so the mock backend can stand in for it. */
export interface SocketLike {
  binaryType: BinaryType;
  send(data: string | Uint8Array<ArrayBuffer>): void;
  close(code?: number): void;
  onopen: ((event: Event) => void) | null;
  onclose: ((event: CloseEvent) => void) | null;
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: Event) => void) | null;
}

export type SocketFactory = (url: string) => SocketLike;

/**
 * `connecting`: the first attempt. `open`: the server said hello. `reconnecting`: the socket
 * dropped and a retry is scheduled or running. `unauthorized`: the server closed it with 4001,
 * so retrying is pointless until the user signs in again. `closed`: stopped on purpose.
 */
export type ConnectionStatus = "connecting" | "open" | "reconnecting" | "unauthorized" | "closed";

/** The close code the server uses when the cookie or token was revoked. */
export const CLOSE_UNAUTHORIZED = 4001;

/** Where an attached session's terminal output goes. PTY bytes never pass through React. */
export interface TerminalSink {
  /** Reset the terminal to `cols` × `rows` and redraw it from the snapshot. */
  snapshot(snapshot: Snapshot): void;
  output(bytes: Uint8Array): void;
  /** The session took another size (another client typed). */
  resized(cols: number, rows: number): void;
  /** The server closed the channel: the session was killed. */
  detached(): void;
}

/** A session attached to this connection. It survives reconnects: the connection re-attaches it. */
export interface Attachment {
  input(data: string): void;
  inputBytes(bytes: Uint8Array): void;
  resize(cols: number, rows: number): void;
  detach(): void;
}

interface AttachmentState {
  session: string;
  cols: number;
  rows: number;
  channel: number | null;
  sink: TerminalSink;
}

const MAX_DELAY_MS = 10_000;
const BASE_DELAY_MS = 500;

/** Exponential backoff with jitter: 250–500ms, 500–1000ms, … up to 5–10s. */
export function backoffDelay(attempt: number, random: () => number = Math.random): number {
  const ceiling = Math.min(MAX_DELAY_MS, BASE_DELAY_MS * 2 ** attempt);
  return Math.round(ceiling / 2 + (random() * ceiling) / 2);
}

/**
 * The one WebSocket of the app (`/api/ws`). It subscribes to the session list and agent events,
 * multiplexes attached sessions over binary channels, and reconnects with backoff. After every
 * reconnect it subscribes again (the server answers with the full session and approval lists)
 * and re-attaches every attached session (each answers with a fresh snapshot).
 */
export class Connection {
  status: ConnectionStatus = "closed";

  private socket: SocketLike | null = null;
  private attempt = 0;
  private retryTimer: ReturnType<typeof setTimeout> | undefined;
  private readonly attachments = new Map<string, AttachmentState>();
  private readonly channels = new Map<number, AttachmentState>();
  private readonly messageListeners = new Set<(message: ServerMessage) => void>();
  private readonly statusListeners = new Set<(status: ConnectionStatus) => void>();
  private readonly url: string;
  private readonly createSocket: SocketFactory;
  private readonly random: () => number;

  constructor(url: string, createSocket: SocketFactory, random: () => number = Math.random) {
    this.url = url;
    this.createSocket = createSocket;
    this.random = random;
  }

  start(): void {
    if (this.status !== "closed" && this.status !== "unauthorized") return;
    this.attempt = 0;
    this.open("connecting");
  }

  stop(): void {
    clearTimeout(this.retryTimer);
    const socket = this.socket;
    this.socket = null;
    this.channels.clear();
    socket?.close(1000);
    this.setStatus("closed");
  }

  /** Retry at once instead of waiting out the backoff: the network came back, or the app did. */
  retryNow(): void {
    if (this.status !== "reconnecting" || this.socket) return;
    clearTimeout(this.retryTimer);
    this.open("reconnecting");
  }

  onMessage(listener: (message: ServerMessage) => void): () => void {
    this.messageListeners.add(listener);
    return () => this.messageListeners.delete(listener);
  }

  onStatus(listener: (status: ConnectionStatus) => void): () => void {
    this.statusListeners.add(listener);
    return () => this.statusListeners.delete(listener);
  }

  send(message: ClientMessage): boolean {
    if (this.status !== "open" || !this.socket) return false;
    this.socket.send(JSON.stringify(message));
    return true;
  }

  /** Streams `session` into `sink` at `cols` × `rows` until `detach()`. */
  attach(session: string, cols: number, rows: number, sink: TerminalSink): Attachment {
    this.attachments.get(session)?.sink.detached();
    const state: AttachmentState = { session, cols, rows, channel: null, sink };
    this.attachments.set(session, state);
    this.send({ type: "attach", session, cols, rows });

    return {
      input: (data) => {
        if (state.channel !== null) this.send({ type: "input", channel: state.channel, data });
      },
      inputBytes: (bytes) => {
        if (state.channel !== null && this.status === "open") this.socket?.send(frame(state.channel, bytes));
      },
      resize: (nextCols, nextRows) => {
        if (nextCols === state.cols && nextRows === state.rows) return;
        state.cols = nextCols;
        state.rows = nextRows;
        if (state.channel !== null) {
          this.send({ type: "resize", channel: state.channel, cols: nextCols, rows: nextRows });
        }
      },
      detach: () => {
        if (this.attachments.get(session) !== state) return;
        this.attachments.delete(session);
        if (state.channel !== null) {
          this.channels.delete(state.channel);
          this.send({ type: "detach", channel: state.channel });
          state.channel = null;
        }
      },
    };
  }

  private open(status: "connecting" | "reconnecting"): void {
    this.setStatus(status);
    const socket = this.createSocket(this.url);
    socket.binaryType = "arraybuffer";
    this.socket = socket;
    socket.onopen = () => {
      socket.send(JSON.stringify({ type: "subscribe", sessions: true, events: true } satisfies ClientMessage));
    };
    socket.onmessage = (event) => {
      if (socket === this.socket) this.receive(event.data);
    };
    socket.onclose = (event) => {
      this.closed(socket, event.code);
    };
  }

  private receive(data: unknown): void {
    if (data instanceof ArrayBuffer) {
      const decoded = unframe(data);
      if (decoded) this.channels.get(decoded.channel)?.sink.output(decoded.bytes);
      return;
    }
    if (typeof data !== "string") return;
    // Messages come from our own server, generated from the same protocol crate.
    const message = JSON.parse(data) as ServerMessage;
    this.route(message);
    for (const listener of this.messageListeners) listener(message);
  }

  private route(message: ServerMessage): void {
    switch (message.type) {
      case "hello":
        this.attempt = 0;
        this.setStatus("open");
        for (const state of this.attachments.values()) {
          state.channel = null;
          this.send({ type: "attach", session: state.session, cols: state.cols, rows: state.rows });
        }
        break;
      case "attached": {
        const state = this.attachments.get(message.session.id);
        if (!state) {
          // Detached while the attach was in flight.
          this.send({ type: "detach", channel: message.channel });
          return;
        }
        state.channel = message.channel;
        this.channels.set(message.channel, state);
        state.sink.snapshot(message.snapshot);
        // The client's size may have changed while the attach was in flight.
        if (state.cols !== message.snapshot.cols || state.rows !== message.snapshot.rows) {
          this.send({ type: "resize", channel: message.channel, cols: state.cols, rows: state.rows });
        }
        break;
      }
      case "snapshot":
        this.channels.get(message.channel)?.sink.snapshot(message.snapshot);
        break;
      case "resized":
        this.channels.get(message.channel)?.sink.resized(message.cols, message.rows);
        break;
      case "detached": {
        const state = this.channels.get(message.channel);
        this.channels.delete(message.channel);
        if (state && this.attachments.get(state.session) === state) {
          state.channel = null;
          this.attachments.delete(state.session);
          state.sink.detached();
        }
        break;
      }
      default:
        break;
    }
  }

  private closed(socket: SocketLike, code: number): void {
    if (socket !== this.socket) return;
    this.socket = null;
    this.channels.clear();
    for (const state of this.attachments.values()) state.channel = null;
    if (code === CLOSE_UNAUTHORIZED) {
      this.setStatus("unauthorized");
      return;
    }
    this.setStatus("reconnecting");
    const delay = backoffDelay(this.attempt, this.random);
    this.attempt += 1;
    this.retryTimer = setTimeout(() => {
      this.open("reconnecting");
    }, delay);
  }

  private setStatus(status: ConnectionStatus): void {
    if (status === this.status) return;
    this.status = status;
    for (const listener of this.statusListeners) listener(status);
  }
}
