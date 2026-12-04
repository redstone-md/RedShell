/** Joins class names, skipping falsy ones. */
export function cx(...classes: (string | false | null | undefined)[]): string {
  return classes.filter(Boolean).join(" ");
}

/** iPhone and iPad, including iPadOS that reports itself as a Mac. */
export function isIOS(): boolean {
  return /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1);
}

/** Running from the Home Screen or as an installed app. */
export function isStandalone(): boolean {
  return (
    window.matchMedia("(display-mode: standalone)").matches ||
    ("standalone" in navigator && navigator.standalone === true)
  );
}

/** On iPhone, Web Push works only once the app is on the Home Screen. */
export function needsInstallForPush(): boolean {
  return isIOS() && !isStandalone();
}

export function pushSupported(): boolean {
  return "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
}

/** Android haptics (§2.2); a no-op where the Vibration API is missing, as on iOS. */
export function haptic(ms: number): void {
  if ("vibrate" in navigator) navigator.vibrate(ms);
}

/** "/home/andy/src/aurora" → "~/src/aurora": home folders shortened, for display only. */
export function displayPath(path: string): string {
  return path.replace(/^\/(?:home|Users)\/[^/]+(?=\/|$)|^\/root(?=\/|$)/, "~");
}

/** "~/src/aurora" → "aurora", for titles of folders. */
export function basename(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  return trimmed.slice(trimmed.lastIndexOf("/") + 1) || trimmed;
}

/** The first label of the server's host: "pi" for pi.tail9c2.ts.net. */
export function shortHost(host: string): string {
  return host.split(":")[0]?.split(".")[0] ?? host;
}

/** "iPhone", "Windows": the kind of device a user agent belongs to. */
export function describeDevice(userAgent: string): string {
  if (/iPhone/.test(userAgent)) return "iPhone";
  if (/iPad/.test(userAgent)) return "iPad";
  if (/Android/.test(userAgent)) return "Android";
  if (/Windows/.test(userAgent)) return "Windows";
  if (/Mac OS X|Macintosh/.test(userAgent)) return "Mac";
  if (/Linux/.test(userAgent)) return "Linux";
  return "Browser";
}

function describeEngine(userAgent: string): string | null {
  if (/Edg\//.test(userAgent)) return "Edge";
  if (/Firefox\//.test(userAgent)) return "Firefox";
  if (/Chrome\//.test(userAgent)) return "Chrome";
  if (/Safari\//.test(userAgent)) return "Safari";
  return null;
}

/** "iPhone · Safari" from a user agent, for the devices list. */
export function describeBrowser(userAgent: string | null): string {
  if (!userAgent) return "Browser";
  const browser = describeEngine(userAgent);
  return browser ? `${describeDevice(userAgent)} · ${browser}` : describeDevice(userAgent);
}
