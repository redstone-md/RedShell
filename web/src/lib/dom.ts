/**
 * A ref callback that focuses its element once, when it mounts. Module-level so its identity is
 * stable and React never calls it again on re-render.
 */
export const focusOnMount = (element: HTMLElement | null) => {
  element?.focus({ preventScroll: true });
};

export const prefersReducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
