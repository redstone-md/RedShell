import { addTransitionType, startTransition } from "react";
import { useNavigate } from "react-router";

/** View transition types: the phone's outlet boundary slides by them (AppLayout, app.css). */
export const NAV_FORWARD = "nav-forward";
export const NAV_BACK = "nav-back";

/**
 * Navigation with the 200ms mobile slide of React's `<ViewTransition>`: `forward` into a
 * session or a detail, `back` out of it. Browsers without View Transitions navigate at once.
 */
export function useNav() {
  const navigate = useNavigate();
  const go = (to: string, type: string) => {
    startTransition(() => {
      addTransitionType(type);
      void navigate(to);
    });
  };
  return {
    forward: (to: string) => go(to, NAV_FORWARD),
    back: (to: string) => go(to, NAV_BACK),
    replace: (to: string) => {
      void navigate(to, { replace: true });
    },
  };
}
