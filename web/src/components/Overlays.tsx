import { Check, CircleAlert } from "lucide-react";
import { type PointerEvent, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useNav } from "../lib/nav";
import { cx } from "../lib/platform";
import { useUpdate } from "../pwa/register";
import { type Toast, useUi } from "../state/ui";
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

/** 12px above the home indicator; `anchoredSlot` is 12px above a session's composer instead. */
const toastSlot = "pointer-events-none fixed inset-x-0 bottom-[calc(var(--safe-bottom)+0.75rem)] z-50 flex justify-center px-4";
const anchoredSlot = "pointer-events-none absolute inset-x-0 bottom-full z-50 mb-3 flex justify-center px-4";

/** The toast's card: text with an optional icon and one action. */
function ToastCard({ toast, onDismiss }: { toast: Omit<Toast, "id">; onDismiss: () => void }) {
  const swipe = useSwipe("down", onDismiss);
  return (
    <div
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
            onDismiss();
          }}
        >
          {toast.action.label}
        </Button>
      )}
    </div>
  );
}

/**
 * The toast of §3.10: bottom centre, 12px above the bottom chrome. In a session it is placed in
 * the session's bottom chrome, so it follows the composer as it grows, the peek bar and the
 * keyboard.
 */
export function ToastHost() {
  const toast = useUi((state) => state.toast);
  const dismiss = useUi((state) => state.dismissToast);
  const anchor = useUi((state) => state.toastAnchor);
  const slot = (
    <div role="status" className={anchor ? anchoredSlot : toastSlot}>
      {toast && <ToastCard key={toast.id} toast={toast} onDismiss={() => dismiss(toast.id)} />}
    </div>
  );
  return anchor ? createPortal(slot, anchor) : slot;
}

/**
 * "A new version is ready" with Reload, while a new service worker waits. It stays until
 * dismissed; the layout shows it on the inbox only, never over a session.
 */
export function UpdateToast() {
  const apply = useUpdate((state) => state.apply);
  const [dismissed, setDismissed] = useState(false);
  if (!apply || dismissed) return null;
  return (
    <div role="status" className={toastSlot}>
      <ToastCard
        toast={{ text: "A new version is ready", tone: "plain", action: { label: "Reload", run: apply } }}
        onDismiss={() => setDismissed(true)}
      />
    </div>
  );
}

/**
 * The banner of §3.11: attention from another session, at the top; tap to review it. Raised only
 * where the inbox isn't on screen (src/state/live.ts), and not rendered on the inbox.
 */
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
            <span className="flex items-center gap-2">
              <span aria-hidden className="size-2 shrink-0 rounded-full bg-primary" />
              <span className="truncate text-body font-medium">{banner.title}</span>
            </span>
            <span className="truncate text-footnote text-muted-foreground">{banner.sessionTitle}</span>
          </span>
        </button>
        <Button variant="ghost" className="min-h-9 px-3" onClick={open}>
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
