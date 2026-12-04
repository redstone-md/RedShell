import { ArrowDown, ArrowLeft, ArrowRight, ArrowUp, ClipboardPaste } from "lucide-react";
import { type PointerEvent, type ReactNode, useRef } from "react";
import { type Arrow, arrow, ESC, paste, SHIFT_TAB, TAB } from "../../lib/keys";
import { cx, haptic } from "../../lib/platform";
import { useKeys } from "../../state/keys";
import { toast } from "../../state/ui";
import type { TerminalController } from "./controller";

const LONG_PRESS_MS = 350;
const REPEAT_DELAY_MS = 400;
const REPEAT_EVERY_MS = 60;

interface KeyProps {
  label: string;
  children: ReactNode;
  disabled: boolean;
  onPress: () => void;
  /** Called instead of `onPress` after a 350ms hold. */
  onLongPress?: () => void;
  /** Repeats `onPress` while held, after 400ms, every 60ms. */
  repeat?: boolean;
  active?: "latched" | "locked";
  hint?: string;
}

/**
 * A 32px cap, at least 36px wide, in a target 8px wider and at least 44×44, so caps are always
 * 8px apart. It never takes focus, so the keyboard stays where it is.
 */
function Key({ label, children, disabled, onPress, onLongPress, repeat = false, active, hint }: KeyProps) {
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const repeater = useRef<ReturnType<typeof setInterval>>(undefined);
  const longPressed = useRef(false);

  const stop = () => {
    clearTimeout(timer.current);
    clearInterval(repeater.current);
  };

  const down = (event: PointerEvent) => {
    event.preventDefault();
    if (disabled) return;
    longPressed.current = false;
    if (onLongPress) {
      timer.current = setTimeout(() => {
        longPressed.current = true;
        haptic(10);
        onLongPress();
      }, LONG_PRESS_MS);
    } else if (repeat) {
      onPress();
      longPressed.current = true;
      timer.current = setTimeout(() => {
        repeater.current = setInterval(onPress, REPEAT_EVERY_MS);
      }, REPEAT_DELAY_MS);
    }
  };

  const up = () => {
    stop();
    if (disabled || longPressed.current) return;
    onPress();
  };

  return (
    <button
      type="button"
      aria-label={label}
      aria-pressed={active ? true : undefined}
      disabled={disabled}
      tabIndex={-1}
      onPointerDown={down}
      onPointerUp={up}
      onPointerLeave={stop}
      onPointerCancel={stop}
      onContextMenu={(event) => event.preventDefault()}
      onClick={(event) => {
        // Keyboard and screen-reader activation (no pointer events).
        if (event.detail === 0 && !disabled) onPress();
      }}
      className="group flex h-11 min-w-11 shrink-0 items-center justify-center px-1 select-none disabled:opacity-40 [-webkit-touch-callout:none]"
    >
      <span
        className={cx(
          "relative flex h-8 min-w-9 items-center justify-center rounded-sm px-1 font-mono text-[min(0.8125rem,16.25px)] lowercase transition-colors duration-(--dur-press)",
          active ? "bg-foreground text-background" : "bg-secondary text-foreground group-active:bg-accent",
          hint && "pr-2.5",
        )}
      >
        <span className={cx(active === "locked" && "border-b-2 border-background")}>{children}</span>
        {hint && <span className="absolute top-[3px] right-1 text-[9px] leading-none text-muted-foreground">{hint}</span>}
      </span>
    </button>
  );
}

const Divider = () => <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-border" />;

const ARROWS: { direction: Arrow; label: string; icon: ReactNode }[] = [
  { direction: "left", label: "Arrow left", icon: <ArrowLeft size={16} /> },
  { direction: "up", label: "Arrow up", icon: <ArrowUp size={16} /> },
  { direction: "down", label: "Arrow down", icon: <ArrowDown size={16} /> },
  { direction: "right", label: "Arrow right", icon: <ArrowRight size={16} /> },
];

/**
 * The key bar of §3.7: Esc, Tab (hold for Shift+Tab), a sticky Ctrl, four arrows that repeat
 * when held, and Paste. It scrolls sideways when it doesn't fit; keys never shrink.
 */
export function KeyBar({ controller, disabled }: { controller: TerminalController | null; disabled: boolean }) {
  const ctrl = useKeys((state) => state.ctrl);
  const tapCtrl = useKeys((state) => state.tapCtrl);
  const modify = useKeys((state) => state.modify);
  const off = disabled || !controller;
  const send = (data: string) => controller?.send(modify(data));

  const onPaste = async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text) controller?.send(paste(text, controller.bracketedPaste));
    } catch {
      toast("Allow clipboard access to paste.", "error");
    }
  };

  return (
    <div
      role="toolbar"
      aria-label="Keys"
      className="scrollbar-none flex h-11 shrink-0 items-center overflow-x-auto border-t border-border bg-background px-[5px]"
    >
      <Key label="Escape" disabled={off} onPress={() => send(ESC)}>
        esc
      </Key>
      <Key
        label="Tab"
        hint="⇧"
        disabled={off}
        onPress={() => send(TAB)}
        onLongPress={() => controller?.send(SHIFT_TAB)}
      >
        tab
      </Key>
      {/* Shift+Tab without the long-press, for screen readers. */}
      <button type="button" className="sr-only" disabled={off} onClick={() => controller?.send(SHIFT_TAB)}>
        Shift Tab
      </button>
      <Key
        label={ctrl === "off" ? "Control" : ctrl === "latched" ? "Control, latched" : "Control, locked"}
        disabled={off}
        active={ctrl === "off" ? undefined : ctrl}
        onPress={() => {
          tapCtrl(performance.now());
          if (useKeys.getState().ctrl !== "off") haptic(8);
        }}
      >
        ctrl
      </Key>
      <Divider />
      {ARROWS.map(({ direction, label, icon }) => (
        <Key key={direction} label={label} disabled={off} repeat onPress={() => controller?.send(arrow(direction, controller.applicationCursor))}>
          {icon}
        </Key>
      ))}
      <Divider />
      <Key label="Paste" disabled={off} onPress={() => void onPaste()}>
        <ClipboardPaste size={16} />
      </Key>
    </div>
  );
}
