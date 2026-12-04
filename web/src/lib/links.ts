import type { MouseEvent } from "react";

/**
 * Runs `navigate` for a plain click on a link (so it can animate), and leaves clicks with a
 * modifier or another button to the browser (new tab, new window).
 */
export function followLink(event: MouseEvent, navigate: () => void): void {
  if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
  event.preventDefault();
  navigate();
}
