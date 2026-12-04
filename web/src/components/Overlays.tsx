import { Check, CircleAlert } from "lucide-react";
import { type PointerEvent, useRef } from "react";
import { useNav } from "../lib/nav";
import { cx } from "../lib/platform";
import { useUi } from "../state/ui";
import { Button } from "./Button";
import { AgentTile } from "./StateBadge";

const SWIPE_PX = 30;

/** Tracks a vertical swipe; calls `onSwipe` when it passes 30px in `direction`. */
function useSwipe(direction: "up" | "down", onSwipe: () => void) {
  const start = useRef<number | null>(null);
  return {
    onPointerDown: (event: PointerEvent) => {
      start.current = event.clientY;
    },
    onPointerUp: (event: PointerEvent) => {
      if (start.current === null) return;
      const delta = event.clientY - start.current;
      start.current = null;
      if ((direction === "down" && delta > SWIPE_PX) || (direction === "up" && delta < -SWIPE_PX)) onSwipe();
    },
  };
}

/** The toast of §3.10: bottom centre, above whatever chrome the screen has at the bottom. */
export function ToastHost() {
  const toast = useUi((state) => state.toast);
  const dismiss = useUi((state) => state.dismissToast);
  const swipe = useSwipe("down", () => {
    if (toast) dismiss(toast.id);
  });
  return (
    <div
      role="status"
      className="pointer-events-none fixed inset-x-0 bottom-[calc(var(--toast-offset,var(--safe-bottom))+0.75rem)] z-50 flex justify-center px-4"
    >
      {toast && (
        <div
          key={toast.id}
          {...swipe}
          className="pointer-events-auto flex min-h-12 w-full max-w-[420px] animate-enter touch-none items-center gap-3 rounded-lg border border-border bg-popover py-1.5 pr-1.5 pl-4 shadow-float"
        >
          {toast.tone === "done" && <Check size={16} className="shrink-0 text-state-done" aria-hidden />}
          {toast.tone === "error" && <CircleAlert size={16} className="shrink-0 text-destructive" aria-hidden />}
          <p className="flex-1 py-1 text-footnote">{toast.text}</p>
          {toast.action && (
            <Button
              variant="ghost"
              className="min-h-9"
              onClick={() => {
                toast.action?.run();
                dismiss(toast.id);
              }}
            >
              {toast.action.label}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}

/** The banner of §3.11: attention from another session, at the top; tap to review it. */
export function BannerHost() {
  const banner = useUi((state) => state.banner);
  const dismiss = useUi((state) => state.dismissBanner);
  const nav = useNav();
  const swipe = useSwipe("up", () => {
    if (banner) dismiss(banner.id);
  });
  if (!banner) return null;
  const open = () => {
    dismiss(banner.id);
    nav.forward(`/s/${encodeURIComponent(banner.session)}`);
  };
  return (
    <div className="pointer-events-none fixed inset-x-0 top-[calc(var(--safe-top)+0.5rem)] z-50 flex justify-center px-2">
      <div
        key={banner.id}
        {...swipe}
        className={cx(
          "pointer-events-auto flex min-h-16 w-full max-w-[480px] touch-none items-center gap-3 rounded-xl border border-border bg-popover py-2 pr-2 pl-3 shadow-float",
          "animate-enter [--enter-from:-8px]",
        )}
      >
        <button type="button" onClick={open} className="flex min-w-0 flex-1 items-center gap-3 text-left">
          <AgentTile kind="agent" agent={banner.agent} />
          <span className="flex min-w-0 flex-col">
            <span className="line-clamp-2 text-body leading-tight font-medium">{banner.title}</span>
            <span className="truncate text-footnote text-muted-foreground">{banner.sessionTitle}</span>
          </span>
        </button>
        <Button variant="ghost" onClick={open}>
          Review
        </Button>
      </div>
    </div>
  );
}

/** The single polite live region that announces arrivals. */
export function LiveRegion() {
  const announcement = useUi((state) => state.announcement);
  return (
    <div aria-live="polite" className="sr-only">
      {announcement}
    </div>
  );
}
