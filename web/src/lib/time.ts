const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

const weekday = new Intl.DateTimeFormat(undefined, { weekday: "short" });
const dayMonth = new Intl.DateTimeFormat(undefined, { day: "numeric", month: "short" });
const relative = new Intl.RelativeTimeFormat(undefined, { numeric: "auto" });
const clockTime = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

/** When a session ended, for its ended bar: "14:02" today, "Mon 14:02" this week, else "3 Mar 14:02". */
export function endedAt(at: number, now: number): string {
  const time = clockTime.format(at);
  if (at >= new Date(now).setHours(0, 0, 0, 0)) return time;
  return `${now - at < 6 * DAY ? weekday.format(at) : dayMonth.format(at)} ${time}`;
}

/** The compact age of a row: "now", "2m", "1h", "Tue", "3 Mar". */
export function shortAge(at: number, now: number): string {
  const age = Math.max(0, now - at);
  if (age < MINUTE) return "now";
  if (age < HOUR) return `${Math.floor(age / MINUTE)}m`;
  if (age < DAY) return `${Math.floor(age / HOUR)}h`;
  if (age < 6 * DAY) return weekday.format(at);
  return dayMonth.format(at);
}

/** The same age for screen readers and sentences: "2 minutes ago", "yesterday". */
export function longAge(at: number, now: number): string {
  const age = Math.max(0, now - at);
  if (age < MINUTE) return "just now";
  if (age < HOUR) return relative.format(-Math.floor(age / MINUTE), "minute");
  if (age < DAY) return relative.format(-Math.floor(age / HOUR), "hour");
  return relative.format(-Math.floor(age / DAY), "day");
}

/** "2m", "45s" for "waiting 2m". */
export function waited(since: number, now: number): string {
  const age = Math.max(0, now - since);
  if (age < MINUTE) return `${Math.floor(age / 1000)}s`;
  if (age < HOUR) return `${Math.floor(age / MINUTE)}m`;
  return `${Math.floor(age / HOUR)}h`;
}

/** "0:45" for countdowns. */
export function clock(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

/** "3 Mar", "today", "yesterday" for passkey and device dates. */
export function day(at: number, now: number): string {
  const start = new Date(now).setHours(0, 0, 0, 0);
  if (at >= start) return "today";
  if (at >= start - DAY) return "yesterday";
  return dayMonth.format(at);
}
