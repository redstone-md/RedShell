// What the key bar and the composer send to the PTY.

export const ESC = "\x1b";
export const TAB = "\t";
export const SHIFT_TAB = "\x1b[Z";
export const RETURN = "\r";

export type Arrow = "up" | "down" | "left" | "right";

const ARROW_FINAL: Record<Arrow, string> = { up: "A", down: "B", right: "C", left: "D" };

/** CSI arrows normally, SS3 arrows when the program turned on application cursor mode. */
export function arrow(direction: Arrow, applicationCursor: boolean): string {
  return `${ESC}${applicationCursor ? "O" : "["}${ARROW_FINAL[direction]}`;
}

/**
 * The control character for a key typed with Ctrl latched: letters and @[\]^_ map to 0x00–0x1f,
 * space to NUL and ? to DEL. Anything else is sent unchanged, without Ctrl.
 */
export function withCtrl(data: string): string {
  if (data.length !== 1) return data;
  const code = data.toUpperCase().charCodeAt(0);
  if (code >= 0x40 && code <= 0x5f) return String.fromCharCode(code & 0x1f);
  if (data === " ") return "\x00";
  if (data === "?") return "\x7f";
  return data;
}

/** Pasted text, wrapped in bracketed-paste markers when the program asked for them. */
export function paste(text: string, bracketed: boolean): string {
  return bracketed ? `${ESC}[200~${text}${ESC}[201~` : text;
}

/** A composer message: the text, then Return. Multi-line text is pasted so it isn't sent line by line. */
export function message(text: string, bracketed: boolean): string {
  return (text.includes("\n") ? paste(text, bracketed) : text) + RETURN;
}
