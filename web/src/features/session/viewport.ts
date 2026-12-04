import { useCallback } from "react";

const KEYBOARD_THRESHOLD_PX = 100;

/**
 * A ref callback that pins the session view to the visual viewport (§2.1): its height follows
 * the on-screen keyboard, so the key bar sits on the keyboard with the composer above it, and
 * `data-keyboard` drops the bottom safe-area inset while the keyboard is up. Android resizes
 * the layout itself (`interactive-widget=resizes-content`); iOS needs these listeners.
 */
export function useVisualViewportFrame(enabled: boolean) {
  return useCallback(
    (element: HTMLElement | null) => {
      const viewport = window.visualViewport;
      if (!enabled || !viewport || !element) return;
      const update = () => {
        element.style.height = `${viewport.height}px`;
        element.style.transform = viewport.offsetTop ? `translateY(${viewport.offsetTop}px)` : "";
        element.toggleAttribute("data-keyboard", window.innerHeight - viewport.height > KEYBOARD_THRESHOLD_PX);
      };
      update();
      viewport.addEventListener("resize", update);
      viewport.addEventListener("scroll", update);
      return () => {
        viewport.removeEventListener("resize", update);
        viewport.removeEventListener("scroll", update);
        element.style.height = "";
        element.style.transform = "";
      };
    },
    [enabled],
  );
}
