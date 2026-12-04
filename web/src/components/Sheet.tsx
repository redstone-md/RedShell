import { type KeyboardEvent, type PointerEvent, type ReactNode, useCallback, useRef, useState } from "react";
import { focusOnMount } from "../lib/dom";
import { useWide } from "../lib/hooks";
import { cx, haptic } from "../lib/platform";
import { Button } from "./Button";

const DISMISS_FRACTION = 0.3;
const DISMISS_VELOCITY = 0.5; // px per ms

interface SheetProps {
  open: boolean;
  /** Drag, Esc or a scrim tap: closes without answering anything. */
  onDismiss: () => void;
  labelledBy: string;
  children: ReactNode;
  /** `page`: a page sheet (New session, a port forward), full height minus the top inset. */
  size?: "fit" | "page";
  /** Width of the centred dialog it becomes in the wide layout. */
  wideWidth?: 520 | 560;
  /**
   * In the wide layout, positioned in its parent (the terminal pane) instead of the window, and
   * held by its bottom edge: it opens centred, and what appears above its actions later (an
   * error) grows it upwards, so the actions never move under the pointer.
   */
  contained?: boolean;
  className?: string;
  /** The close animation finished and the sheet is gone. */
  onClosed?: () => void;
}

type Phase = "open" | "closing" | "closed";

/**
 * A bottom sheet (§3.9, §4.6): slides up, follows a drag 1:1 and dismisses past 30% or a fast
 * flick; on wide screens it is a centred dialog. Drags start on the grabber or on any element of
 * the content marked `data-sheet-handle` (its header). Focus moves to the title when the content
 * puts `focusOnMount` on it.
 */
export function Sheet({ open, onDismiss, labelledBy, children, size = "fit", wideWidth = 560, contained = false, className, onClosed }: SheetProps) {
  const wide = useWide();
  const [phase, setPhase] = useState<Phase>(open ? "open" : "closed");
  const [wasOpen, setWasOpen] = useState(open);
  if (open !== wasOpen) {
    setWasOpen(open);
    setPhase(open ? "open" : "closing");
  }

  const panel = useRef<HTMLDivElement | null>(null);
  const drag = useRef<{ startY: number; lastY: number; lastT: number; velocity: number; armed: boolean } | null>(null);
  const anchored = wide && contained;
  const attach = useCallback(
    (element: HTMLDivElement | null) => {
      panel.current = element;
      if (!element || !anchored) return;
      // Offsets ignore the entry transform, so this is where the centred dialog settles.
      element.style.bottom = `calc(50% - ${element.offsetHeight / 2}px)`;
      element.style.top = "auto";
      element.style.translate = "-50% 0";
    },
    [anchored],
  );

  if (phase === "closed") return null;

  const onPointerDown = (event: PointerEvent) => {
    if (wide || event.button !== 0) return;
    if (!(event.target instanceof Element) || !event.target.closest("[data-sheet-handle]")) return;
    // A button in the header (Cancel, Done) keeps its tap: capturing the pointer would take its click.
    if (event.target.closest("button, a, input")) return;
    drag.current = { startY: event.clientY, lastY: event.clientY, lastT: event.timeStamp, velocity: 0, armed: false };
    event.currentTarget.setPointerCapture(event.pointerId);
  };

  const onPointerMove = (event: PointerEvent) => {
    const state = drag.current;
    const element = panel.current;
    if (!state || !element) return;
    const offset = Math.max(0, event.clientY - state.startY);
    const dt = Math.max(1, event.timeStamp - state.lastT);
    state.velocity = (event.clientY - state.lastY) / dt;
    state.lastY = event.clientY;
    state.lastT = event.timeStamp;
    element.style.transition = "none";
    element.style.transform = `translateY(${offset}px)`;
    const armed = offset > element.offsetHeight * DISMISS_FRACTION;
    if (armed && !state.armed) haptic(15);
    state.armed = armed;
  };

  const onPointerUp = () => {
    const state = drag.current;
    const element = panel.current;
    drag.current = null;
    if (!state || !element) return;
    const offset = Math.max(0, state.lastY - state.startY);
    if (offset > element.offsetHeight * DISMISS_FRACTION || state.velocity > DISMISS_VELOCITY) {
      element.style.setProperty("--drag", `${offset}px`);
      element.style.transform = "";
      element.style.transition = "";
      onDismiss();
      return;
    }
    element.style.transition = "transform var(--dur-base) var(--ease-out)";
    element.style.transform = "translateY(0)";
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      onDismiss();
    }
  };

  const closing = phase === "closing";

  return (
    <div className={cx(contained && wide ? "absolute" : "fixed", "inset-0 z-40")} onKeyDown={onKeyDown}>
      <div
        aria-hidden
        className={cx(
          "absolute inset-0",
          wide ? "bg-(--scrim-dialog)" : "bg-(--scrim-sheet)",
          closing ? "animate-[fade-out_var(--dur-base)_var(--ease-in)_both]" : "animate-fade",
        )}
        onClick={onDismiss}
      />
      <div
        ref={attach}
        role="dialog"
        aria-modal="true"
        aria-labelledby={labelledBy}
        onAnimationEnd={(event) => {
          if (closing && event.target === event.currentTarget) {
            setPhase("closed");
            onClosed?.();
          }
        }}
        onPointerDown={onPointerDown}
        onPointerMove={onPointerMove}
        onPointerUp={onPointerUp}
        onPointerCancel={onPointerUp}
        className={cx(
          "absolute flex flex-col border border-border bg-popover",
          wide
            ? cx(
                "top-1/2 left-1/2 max-h-[80vh] w-[calc(100%-2rem)] -translate-1/2 rounded-xl",
                closing ? "animate-[fade-out_var(--dur-fast)_var(--ease-in)_both]" : "animate-[dialog-in_var(--dur-base)_var(--ease-out)_both]",
              )
            : cx(
                "inset-x-0 bottom-0 rounded-t-sheet border-b-0 px-safe shadow-sheet",
                size === "page" ? "top-[calc(var(--safe-top)+0.75rem)]" : "max-h-[88dvh]",
                closing ? "animate-[sheet-out_var(--dur-base)_var(--ease-in)_both]" : "animate-[sheet-in_var(--dur-sheet)_var(--ease-sheet)_both]",
              ),
          className,
        )}
        style={wide ? { maxWidth: wideWidth } : undefined}
      >
        {!wide && (
          <div data-sheet-handle className="flex h-6 shrink-0 touch-none justify-center pt-2">
            <div aria-hidden className="h-[5px] w-9 rounded-full bg-muted-foreground/40" />
          </div>
        )}
        {children}
      </div>
    </div>
  );
}

interface SheetHeaderProps {
  /** The title's id, which the sheet's `labelledBy` names. */
  id: string;
  title: string;
  onCancel: () => void;
  /** A ghost button on the right: Done, Save. */
  action?: ReactNode;
}

/** A page sheet's 52px header (§4.6): ghost Cancel, the title centred, an optional action. */
export function SheetHeader({ id, title, onCancel, action }: SheetHeaderProps) {
  return (
    <div data-sheet-handle className="relative flex h-13 shrink-0 items-center justify-between px-1">
      <Button variant="ghost" onClick={onCancel}>
        Cancel
      </Button>
      <h2
        ref={focusOnMount}
        tabIndex={-1}
        id={id}
        className="pointer-events-none absolute inset-x-24 truncate text-center text-heading outline-none focus:shadow-none"
      >
        {title}
      </h2>
      {action}
    </div>
  );
}
