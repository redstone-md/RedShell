import { FitAddon } from "@xterm/addon-fit";
import { Unicode11Addon } from "@xterm/addon-unicode11";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import type { Attachment, Connection } from "../../api/socket";
import type { Snapshot } from "../../api/types";
import { FONT_SIZE } from "../../state/prefs";
import { terminalTheme } from "./theme";

/** What the session view shows around the terminal. */
export interface TerminalState {
  /** The first snapshot has been drawn. */
  ready: boolean;
  /** xterm has the keyboard: direct mode, the composer steps aside. */
  focused: boolean;
  /** Scrolled up into the scrollback: show "Scroll to bottom". */
  scrolledUp: boolean;
  /** The server closed the channel: the session was killed. */
  detached: boolean;
}

interface Options {
  connection: Connection;
  session: string;
  fontSize: number;
  screenReader: boolean;
  /** A key typed into xterm, on its way to the PTY (the key bar's Ctrl latch applies to it). */
  modify: (data: string) => string;
  onState: (state: Partial<TerminalState>) => void;
  /** Pinch-zoom changed the font: "11px · 57 columns". */
  onZoom: (fontSize: number, cols: number) => void;
}

const FIT_DEBOUNCE_MS = 150;
const KEYBOARD_THRESHOLD_PX = 100;
const SIDE_PADDING_PX = 8;
/** The width the fit addon reserves for xterm's scrollbar. */
const SCROLLBAR_PX = 14;

/** Replies xterm's own emulator makes to queries; the server's terminal already answered them. */
// eslint-disable-next-line no-control-regex -- matching escape sequences is the point
const REPORT = /^\x1b(\[[?>=]?[\d;]*[cRnt]|\][\d;]+[^\x07\x1b]*(\x07|\x1b\\)|P[^\x1b]*\x1b\\)$/;

const keyboardOpen = () => {
  const viewport = window.visualViewport;
  return viewport !== null && window.innerHeight - viewport.height > KEYBOARD_THRESHOLD_PX;
};

const finePointer = () => window.matchMedia("(pointer: fine)").matches;

/**
 * One session's terminal: xterm.js, its attachment on the WebSocket, and the sizing rules of
 * §2.1. PTY bytes go straight from the socket into xterm, never through React.
 *
 * The grid is fitted to the terminal area only when its width changes (rotation), the font
 * changes (pinch) or with a mouse; the on-screen keyboard only clips it. The clip shows the
 * block of rows that ends at the cursor, so an agent's input box stays in view.
 */
export class TerminalController {
  readonly term: Terminal;
  private readonly fit = new FitAddon();
  private readonly options: Options;
  private attachment: Attachment | null = null;
  private area: HTMLElement | null = null;
  private box: HTMLElement | null = null;
  private lastWidth = 0;
  private fitTimer: ReturnType<typeof setTimeout> | undefined;
  private clipFrame = 0;
  private writes = 0;
  /** A pinch is resizing the font: report the new grid once it is fitted. */
  private zooming = false;
  private readonly cleanups: (() => void)[] = [];

  constructor(options: Options) {
    this.options = options;
    this.term = new Terminal({
      fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--font-mono"),
      fontSize: options.fontSize,
      lineHeight: 1.2,
      cursorBlink: false,
      cursorStyle: "block",
      cursorInactiveStyle: "block",
      scrollback: 5000,
      allowProposedApi: true,
      screenReaderMode: options.screenReader,
      theme: terminalTheme(),
      macOptionIsMeta: true,
    });
    this.term.loadAddon(this.fit);
    this.term.loadAddon(new Unicode11Addon());
    this.term.unicode.activeVersion = "11";
    this.term.loadAddon(new WebLinksAddon());
  }

  /** Opens xterm in `box`, inside the clipping `area`, and attaches the session. */
  mount(area: HTMLElement, box: HTMLElement): void {
    this.area = area;
    this.box = box;
    this.term.open(box);
    this.useWebgl();
    this.sizeGrid();

    const { term } = this;
    const disposables = [
      term.onData((data) => {
        if (this.writes > 0 && REPORT.test(data)) return;
        this.attachment?.input(this.options.modify(data));
      }),
      term.onBinary((data) => {
        this.attachment?.inputBytes(Uint8Array.from(data, (c) => c.charCodeAt(0)));
      }),
      term.onCursorMove(() => this.scheduleClip()),
      term.onScroll(() => this.reportScroll()),
      term.onRender(() => this.scheduleClip()),
    ];
    this.cleanups.push(() => {
      for (const disposable of disposables) disposable.dispose();
    });

    const textarea = term.textarea;
    if (textarea) {
      const focus = () => this.options.onState({ focused: true });
      const blur = () => this.options.onState({ focused: false });
      textarea.addEventListener("focus", focus);
      textarea.addEventListener("blur", blur);
      this.cleanups.push(() => {
        textarea.removeEventListener("focus", focus);
        textarea.removeEventListener("blur", blur);
      });
    }

    const resize = new ResizeObserver(() => this.onAreaResize());
    resize.observe(area);
    this.cleanups.push(() => resize.disconnect());

    const themeWatch = new MutationObserver(() => {
      term.options.theme = terminalTheme();
    });
    themeWatch.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
    this.cleanups.push(() => themeWatch.disconnect());

    this.cleanups.push(this.watchTouch(area));

    this.attachment = this.options.connection.attach(this.options.session, term.cols, term.rows, {
      snapshot: (snapshot) => this.drawSnapshot(snapshot),
      output: (bytes) => this.write(bytes),
      resized: (cols, rows) => {
        term.resize(cols, rows);
        this.scheduleClip();
      },
      detached: () => this.options.onState({ detached: true }),
    });
  }

  dispose(): void {
    clearTimeout(this.fitTimer);
    cancelAnimationFrame(this.clipFrame);
    this.attachment?.detach();
    this.attachment = null;
    for (const cleanup of this.cleanups) cleanup();
    this.term.dispose();
  }

  /** Sends keys or text to the PTY as if typed. */
  send(data: string): void {
    this.attachment?.input(data);
  }

  get applicationCursor(): boolean {
    return this.term.modes.applicationCursorKeysMode;
  }

  get bracketedPaste(): boolean {
    return this.term.modes.bracketedPasteMode;
  }

  focus(): void {
    this.term.focus();
  }

  scrollToBottom(): void {
    this.term.scrollToBottom();
  }

  setFontSize(size: number): void {
    if (this.term.options.fontSize === size) return;
    this.term.options.fontSize = size;
    this.lastWidth = 0;
    this.scheduleFit();
  }

  setScreenReader(on: boolean): void {
    this.term.options.screenReaderMode = on;
  }

  /** The text on screen, for the native selection of "Select text". */
  visibleText(): string {
    const buffer = this.term.buffer.active;
    const lines: string[] = [];
    for (let y = buffer.viewportY; y < buffer.viewportY + this.term.rows; y++) {
      lines.push(buffer.getLine(y)?.translateToString(true) ?? "");
    }
    return lines.join("\n").replace(/\n+$/, "");
  }

  /**
   * WebGL draws box-drawing and block characters as continuous glyphs (the DOM renderer leaves
   * gaps between rows at a 1.2 line height) and is faster; the DOM renderer stays as the fallback.
   */
  private useWebgl(): void {
    try {
      const webgl = new WebglAddon();
      webgl.onContextLoss(() => webgl.dispose());
      this.term.loadAddon(webgl);
    } catch {
      // No WebGL2 here: keep the DOM renderer.
    }
  }

  private drawSnapshot(snapshot: Snapshot): void {
    this.term.reset();
    this.term.resize(snapshot.cols, snapshot.rows);
    this.write(snapshot.data, () => this.options.onState({ ready: true }));
  }

  private write(data: string | Uint8Array, done?: () => void): void {
    this.writes += 1;
    this.term.write(data, () => {
      this.writes -= 1;
      done?.();
    });
  }

  private onAreaResize(): void {
    const area = this.area;
    if (!area) return;
    const widthChanged = area.clientWidth !== this.lastWidth;
    if (widthChanged || finePointer() || !keyboardOpen()) this.scheduleFit();
    else this.scheduleClip();
  }

  private scheduleFit(): void {
    clearTimeout(this.fitTimer);
    this.fitTimer = setTimeout(() => this.sizeGrid(), this.lastWidth === 0 ? 0 : FIT_DEBOUNCE_MS);
  }

  /** Fits the grid to the area as it is now, and asks the session for that size. */
  private sizeGrid(): void {
    const { area, box } = this;
    if (!area || !box) return;
    this.lastWidth = area.clientWidth;
    box.style.height = `${area.clientHeight}px`;
    // The fit addon keeps room for the scrollbar; on touch screens it is hidden (app.css), so
    // that room is added back and the columns use the full width.
    const scrollbar = finePointer() ? 0 : SCROLLBAR_PX;
    box.style.width = `${Math.max(0, area.clientWidth - 2 * SIDE_PADDING_PX + scrollbar)}px`;
    const size = this.fit.proposeDimensions();
    if (size && Number.isFinite(size.cols) && Number.isFinite(size.rows)) {
      const cols = Math.max(20, size.cols);
      const rows = Math.max(5, size.rows);
      this.term.resize(cols, rows);
      this.attachment?.resize(cols, rows);
      if (this.zooming) this.options.onZoom(this.term.options.fontSize ?? FONT_SIZE.initial, cols);
    }
    this.zooming = false;
    this.scheduleClip();
  }

  /** One cell in CSS pixels, from the rendered screen. */
  private cellSize(): { width: number; height: number } | null {
    const screen = this.box?.querySelector<HTMLElement>(".xterm-screen");
    if (!screen || this.term.cols === 0 || this.term.rows === 0) return null;
    const width = screen.clientWidth / this.term.cols;
    const height = screen.clientHeight / this.term.rows;
    return width > 0 && height > 0 ? { width, height } : null;
  }

  private scheduleClip(): void {
    if (this.clipFrame) return;
    this.clipFrame = requestAnimationFrame(() => {
      this.clipFrame = 0;
      this.clip();
    });
  }

  /** offset = clamp(cursorRow + 1 − visibleRows, 0, rows − visibleRows), in whole rows. */
  private clip(): void {
    const { area, box, term } = this;
    const size = this.cellSize();
    if (!area || !box || !size) return;
    const cell = size.height;
    const visibleRows = Math.floor(area.clientHeight / cell);
    const cursorRow = term.buffer.active.cursorY;
    const offset = visibleRows >= term.rows ? 0 : Math.min(Math.max(cursorRow + 1 - visibleRows, 0), term.rows - visibleRows);
    box.style.transform = offset ? `translateY(${-offset * cell}px)` : "";
  }

  private reportScroll(): void {
    const buffer = this.term.buffer.active;
    this.options.onState({ scrolledUp: buffer.viewportY < buffer.baseY });
  }

  /**
   * Touch: one finger scrolls the scrollback (xterm's selection stays off), two fingers pinch
   * the font size between 10 and 20px.
   */
  private watchTouch(area: HTMLElement): () => void {
    let lastY = 0;
    let carry = 0;
    let pinchStart = 0;
    let fontAtStart: number = FONT_SIZE.initial;
    const distance = (touches: TouchList) => {
      const [a, b] = [touches[0], touches[1]];
      return a && b ? Math.hypot(a.clientX - b.clientX, a.clientY - b.clientY) : 0;
    };
    const start = (event: TouchEvent) => {
      if (event.touches.length === 2) {
        pinchStart = distance(event.touches);
        fontAtStart = this.term.options.fontSize ?? FONT_SIZE.initial;
      } else {
        lastY = event.touches[0]?.clientY ?? 0;
        carry = 0;
      }
    };
    const move = (event: TouchEvent) => {
      if (event.touches.length === 2 && pinchStart > 0) {
        event.preventDefault();
        const size = Math.round(Math.min(FONT_SIZE.max, Math.max(FONT_SIZE.min, (fontAtStart * distance(event.touches)) / pinchStart)));
        if (size !== this.term.options.fontSize) {
          this.zooming = true;
          this.setFontSize(size);
        }
        return;
      }
      const y = event.touches[0]?.clientY ?? lastY;
      const cell = this.cellSize()?.height ?? 16;
      carry += lastY - y;
      lastY = y;
      const lines = Math.trunc(carry / cell);
      if (lines !== 0) {
        carry -= lines * cell;
        this.term.scrollLines(lines);
      }
      event.preventDefault();
    };
    const end = () => {
      pinchStart = 0;
    };
    area.addEventListener("touchstart", start, { passive: true });
    area.addEventListener("touchmove", move, { passive: false });
    area.addEventListener("touchend", end);
    return () => {
      area.removeEventListener("touchstart", start);
      area.removeEventListener("touchmove", move);
      area.removeEventListener("touchend", end);
    };
  }
}
