import { useState, useSyncExternalStore } from "react";

/** Matches a media query, live. */
export function useMediaQuery(query: string): boolean {
  return useSyncExternalStore(
    (onChange) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", onChange);
      return () => list.removeEventListener("change", onChange);
    },
    () => window.matchMedia(query).matches,
  );
}

/** The 900px wide layout (§4.10). */
export const WIDE_QUERY = "(min-width: 900px)";
export const useWide = () => useMediaQuery(WIDE_QUERY);

/** A mouse or trackpad: the key bar hides in the wide layout. */
export const useFinePointer = () => useMediaQuery("(pointer: fine)");

/** A shared clock per interval: one timer, however many components read it. */
class Clock {
  now = Date.now();
  private readonly listeners = new Set<() => void>();
  private timer: ReturnType<typeof setInterval> | null = null;
  private readonly interval: number;

  constructor(interval: number) {
    this.interval = interval;
  }

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    this.timer ??= setInterval(() => {
      this.now = Date.now();
      for (const notify of this.listeners) notify();
    }, this.interval);
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0 && this.timer) {
        clearInterval(this.timer);
        this.timer = null;
      }
    };
  };

  snapshot = () => {
    if (this.timer === null) this.now = Date.now();
    return this.now;
  };
}

const clocks = new Map<number, Clock>();

function clock(interval: number): Clock {
  let found = clocks.get(interval);
  if (!found) {
    found = new Clock(interval);
    clocks.set(interval, found);
  }
  return found;
}

/**
 * The current time, refreshed every `interval` ms and shared by every component on the same
 * interval, so all relative times on screen change together.
 */
export function useNow(interval = 15_000): number {
  const shared = clock(interval);
  return useSyncExternalStore(shared.subscribe, shared.snapshot);
}

/** A countdown in ms, such as a rate limit's: `start(ms)` sets it going, and `remaining` reaches 0. */
export function useCountdown(): { remaining: number; start: (ms: number) => void } {
  const [until, setUntil] = useState<number | null>(null);
  const now = useNow(until === null ? 60_000 : 250);
  return { remaining: until === null ? 0 : Math.max(0, until - now), start: (ms) => setUntil(Date.now() + ms) };
}
