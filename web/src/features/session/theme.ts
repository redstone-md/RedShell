import type { ITheme } from "@xterm/xterm";

/** The light ANSI palette: `TerminalPalette::default_for(Light)` in crates/redshell-theme. */
const LIGHT_ANSI = [
  "#18181b",
  "#dc2626",
  "#16a34a",
  "#a16207",
  "#2563eb",
  "#9333ea",
  "#0891b2",
  "#71717a",
  "#52525b",
  "#ef4444",
  "#22c55e",
  "#ca8a04",
  "#3b82f6",
  "#a855f7",
  "#06b6d4",
  "#27272a",
] as const;

const ANSI_NAMES = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
  "brightBlack",
  "brightRed",
  "brightGreen",
  "brightYellow",
  "brightBlue",
  "brightMagenta",
  "brightCyan",
  "brightWhite",
] as const satisfies readonly (keyof ITheme)[];

let probe: CanvasRenderingContext2D | null = null;

/** Any CSS colour (the theme is in oklch) as `rgba(…)`, which xterm's colour parser understands. */
function toRgba(color: string, alpha = 1): string {
  probe ??= document.createElement("canvas").getContext("2d", { willReadFrequently: true });
  if (!probe) return color;
  probe.clearRect(0, 0, 1, 1);
  probe.fillStyle = color;
  probe.fillRect(0, 0, 1, 1);
  const [r = 0, g = 0, b = 0, a = 255] = probe.getImageData(0, 0, 1, 1).data;
  return `rgba(${r}, ${g}, ${b}, ${((a / 255) * alpha).toFixed(3)})`;
}

/**
 * The xterm theme of the current appearance (§1.2 Terminal): dark from redshell.css's terminal
 * block, light from the desktop's light palette over the UI tokens.
 */
export function terminalTheme(): ITheme {
  const style = getComputedStyle(document.documentElement);
  const token = (name: string) => style.getPropertyValue(name).trim();
  const dark = document.documentElement.classList.contains("dark");
  const ansi = ANSI_NAMES.map((_, i) => (dark ? token(`--terminal-ansi-${i}`) : LIGHT_ANSI[i] ?? ""));
  const theme: ITheme = {
    background: toRgba(token(dark ? "--terminal-background" : "--background")),
    foreground: toRgba(token("--foreground")),
    cursor: toRgba(token("--primary")),
    cursorAccent: toRgba(token("--primary-foreground")),
    selectionBackground: toRgba(token("--primary"), 0.28),
    scrollbarSliderBackground: toRgba(token("--muted-foreground"), 0.25),
    scrollbarSliderHoverBackground: toRgba(token("--muted-foreground"), 0.4),
    scrollbarSliderActiveBackground: toRgba(token("--muted-foreground"), 0.5),
  };
  ANSI_NAMES.forEach((name, i) => {
    theme[name] = ansi[i];
  });
  return theme;
}
