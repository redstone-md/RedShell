import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { frame, unframe } from "./framing";
import { backoffDelay, CLOSE_UNAUTHORIZED, Connection, type SocketLike, type TerminalSink } from "./socket";
import type { ClientMessage, ServerMessage, SessionInfo, Snapshot } from "./types";

/** A socket the test drives: it records what the client sends and plays the server. */
class FakeSocket implements SocketLike {
  binaryType: BinaryType = "blob";
  onopen: ((event: Event) => void) | null = null;
  onclose: ((event: CloseEvent) => void) | null = null;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: Event) => void) | null = null;
  readonly sent: (ClientMessage | Uint8Array)[] = [];

  send(data: string | Uint8Array<ArrayBuffer>): void {
    this.sent.push(typeof data === "string" ? (JSON.parse(data) as ClientMessage) : data);
  }

  close(): void {
    this.drop(1000);
  }

  open(): void {
    this.onopen?.(new Event("open"));
  }

  receive(message: ServerMessage): void {
    this.onmessage?.(new MessageEvent("message", { data: JSON.stringify(message) }));
  }

  receiveBytes(channel: number, text: string): void {
    this.onmessage?.(new MessageEvent("message", { data: frame(channel, new TextEncoder().encode(text)).buffer }));
  }

  drop(code: number): void {
    this.onclose?.(new CloseEvent("close", { code }));
  }

  messages(): ClientMessage[] {
    return this.sent.filter((m): m is ClientMessage => !(m instanceof Uint8Array));
  }
}

const SNAPSHOT: Snapshot = {
  cols: 80,
  rows: 24,
  data: "$ ",
  modes: {
    alt_screen: false,
    app_cursor: false,
    app_keypad: false,
    bracketed_paste: true,
    mouse_tracking: null,
    mouse_encoding: "normal",
    focus_reporting: false,
    cursor_visible: true,
    cursor_shape: "block",
    cursor_blinking: false,
    title: null,
  },
};

const session = (id: string) => ({ id }) as SessionInfo;

const hello: ServerMessage = { type: "hello", protocol_version: 1, user: { id: 1, username: "andy", created_at: 0 } };

function sink() {
  return {
    snapshot: vi.fn<(snapshot: Snapshot) => void>(),
    output: vi.fn<(bytes: Uint8Array) => void>(),
    resized: vi.fn<(cols: number, rows: number) => void>(),
    detached: vi.fn<() => void>(),
  } satisfies TerminalSink;
}

describe("framing", () => {
  it("puts a big-endian channel before the bytes, like the server", () => {
    const framed = frame(0x0102, new TextEncoder().encode("hi"));
    expect([...framed]).toEqual([1, 2, 104, 105]);
    const decoded = unframe(framed.buffer);
    expect(decoded?.channel).toBe(0x0102);
    expect(new TextDecoder().decode(decoded?.bytes)).toBe("hi");
  });

  it("rejects frames too short for a channel", () => {
    expect(unframe(new Uint8Array([7]))).toBeNull();
    expect(unframe(new Uint8Array([0, 7]))?.bytes.length).toBe(0);
  });
});

describe("backoffDelay", () => {
  it("doubles from 500ms up to 10s, with jitter in the upper half", () => {
    expect(backoffDelay(0, () => 0)).toBe(250);
    expect(backoffDelay(0, () => 1)).toBe(500);
    expect(backoffDelay(3, () => 1)).toBe(4000);
    expect(backoffDelay(10, () => 1)).toBe(10_000);
  });
});

describe("Connection", () => {
  let sockets: FakeSocket[];
  let connection: Connection;
  const latest = () => sockets[sockets.length - 1] ?? new FakeSocket();

  beforeEach(() => {
    vi.useFakeTimers();
    sockets = [];
    connection = new Connection(
      "ws://test/api/ws",
      () => {
        const socket = new FakeSocket();
        sockets.push(socket);
        return socket;
      },
      () => 1,
    );
  });

  afterEach(() => {
    connection.stop();
    vi.useRealTimers();
  });

  it("subscribes on open and is open once the server says hello", () => {
    connection.start();
    expect(connection.status).toBe("connecting");
    latest().open();
    expect(latest().messages()).toEqual([{ type: "subscribe", sessions: true, events: true }]);
    latest().receive(hello);
    expect(connection.status).toBe("open");
  });

  it("routes binary frames to the attached session and sends input on its channel", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    const terminal = sink();
    const attachment = connection.attach("s1", 47, 39, terminal);
    expect(latest().messages()).toContainEqual({ type: "attach", session: "s1", cols: 47, rows: 39 });

    latest().receive({ type: "attached", channel: 3, session: session("s1"), snapshot: { ...SNAPSHOT, cols: 47, rows: 39 } });
    expect(terminal.snapshot).toHaveBeenCalledOnce();
    latest().receiveBytes(3, "out");
    latest().receiveBytes(9, "someone else's");
    expect(terminal.output).toHaveBeenCalledOnce();

    attachment.input("ls\r");
    expect(latest().messages()).toContainEqual({ type: "input", channel: 3, data: "ls\r" });
  });

  it("asks for its own size when the session was another size at attach", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    connection.attach("s1", 47, 39, sink());
    latest().receive({ type: "attached", channel: 1, session: session("s1"), snapshot: SNAPSHOT });
    expect(latest().messages()).toContainEqual({ type: "resize", channel: 1, cols: 47, rows: 39 });
  });

  it("reconnects with backoff, then resubscribes and re-attaches with a fresh snapshot", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    const terminal = sink();
    const attachment = connection.attach("s1", 47, 39, terminal);
    latest().receive({ type: "attached", channel: 1, session: session("s1"), snapshot: SNAPSHOT });

    latest().drop(1006);
    expect(connection.status).toBe("reconnecting");
    attachment.input("lost");
    expect(sockets).toHaveLength(1);

    vi.advanceTimersByTime(500);
    expect(sockets).toHaveLength(2);
    latest().open();
    latest().receive(hello);
    expect(connection.status).toBe("open");
    expect(latest().messages()).toEqual([
      { type: "subscribe", sessions: true, events: true },
      { type: "attach", session: "s1", cols: 47, rows: 39 },
    ]);

    latest().receive({ type: "attached", channel: 5, session: session("s1"), snapshot: { ...SNAPSHOT, cols: 47, rows: 39 } });
    expect(terminal.snapshot).toHaveBeenCalledTimes(2);
    attachment.input("back");
    expect(latest().messages()).toContainEqual({ type: "input", channel: 5, data: "back" });
  });

  it("backs off longer after each failed attempt and resets after a hello", () => {
    connection.start();
    latest().drop(1006);
    vi.advanceTimersByTime(500);
    expect(sockets).toHaveLength(2);
    latest().drop(1006);
    vi.advanceTimersByTime(999);
    expect(sockets).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(sockets).toHaveLength(3);
    latest().open();
    latest().receive(hello);
    latest().drop(1006);
    vi.advanceTimersByTime(500);
    expect(sockets).toHaveLength(4);
  });

  it("retries at once when asked, instead of waiting out the backoff", () => {
    connection.start();
    latest().drop(1006);
    connection.retryNow();
    expect(sockets).toHaveLength(2);
  });

  it("stops retrying when the server closes for a revoked sign-in", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    latest().drop(CLOSE_UNAUTHORIZED);
    expect(connection.status).toBe("unauthorized");
    vi.advanceTimersByTime(60_000);
    expect(sockets).toHaveLength(1);
  });

  it("tells the terminal when its session is killed, and detaches when asked", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    const terminal = sink();
    const attachment = connection.attach("s1", 47, 39, terminal);
    latest().receive({ type: "attached", channel: 2, session: session("s1"), snapshot: SNAPSHOT });
    latest().receive({ type: "detached", channel: 2 });
    expect(terminal.detached).toHaveBeenCalledOnce();

    const other = connection.attach("s2", 47, 39, sink());
    latest().receive({ type: "attached", channel: 4, session: session("s2"), snapshot: SNAPSHOT });
    other.detach();
    expect(latest().messages()).toContainEqual({ type: "detach", channel: 4 });
    attachment.input("nothing");
    expect(latest().messages()).not.toContainEqual({ type: "input", channel: 2, data: "nothing" });
  });

  it("detaches an attach that was cancelled while in flight", () => {
    connection.start();
    latest().open();
    latest().receive(hello);
    connection.attach("s1", 47, 39, sink()).detach();
    latest().receive({ type: "attached", channel: 7, session: session("s1"), snapshot: SNAPSHOT });
    expect(latest().messages()).toContainEqual({ type: "detach", channel: 7 });
  });
});
