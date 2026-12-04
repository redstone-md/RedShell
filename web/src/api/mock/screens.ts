// Terminal screens of the mock backend, rendered as ANSI for the size a client attaches with.
// Agents redraw the whole screen with their input box at the bottom, like Claude Code;
// shells append, like a shell.

const ESC = "\x1b[";
export const sgr = (codes: string, text: string) => `${ESC}${codes}m${text}${ESC}0m`;
export const dim = (text: string) => sgr("2", text);
export const bold = (text: string) => sgr("1", text);

// eslint-disable-next-line no-control-regex -- matching escape sequences is the point
const ANSI = /\x1b\[[0-9;?]*[A-Za-z]/g;
const visibleLength = (line: string) => Array.from(line.replace(ANSI, "")).length;

export interface AgentScreen {
  kind: "agent";
  accent: string;
  transcript: string[];
  input: string;
  footer: string;
}

export interface ShellScreen {
  kind: "shell";
  /** Everything printed so far, including the prompt of the current line. */
  text: string;
  prompt: string;
  input: string;
}

export type Screen = AgentScreen | ShellScreen;

function rowsOf(line: string, cols: number): number {
  return Math.max(1, Math.ceil(visibleLength(line) / cols));
}

function clip(text: string, width: number): string {
  const chars = Array.from(text);
  return chars.length <= width ? text : `${chars.slice(0, Math.max(0, width - 1)).join("")}…`;
}

/** The whole screen: transcript, padding, then the input box and footer on the last four rows. */
function renderAgent(screen: AgentScreen, cols: number, rows: number): string {
  const inner = Math.max(4, cols - 2);
  const field = clip(screen.input, inner - 3);
  const box = [
    dim(`╭${"─".repeat(inner)}╮`),
    `${dim("│")} ${sgr(screen.accent, ">")} ${field}${" ".repeat(Math.max(0, inner - 3 - visibleLength(field)))}${dim("│")}`,
    dim(`╰${"─".repeat(inner)}╯`),
    dim(clip(`  ${screen.footer}`, cols)),
  ];
  const used = screen.transcript.reduce((sum, line) => sum + rowsOf(line, cols), 0);
  const padding = Math.max(0, rows - box.length - used);
  const lines = [...screen.transcript, ...Array<string>(padding).fill(""), ...box];
  const cursorRow = rows - 2;
  const cursorCol = 5 + visibleLength(field);
  return `${ESC}H${ESC}2J${lines.join("\r\n")}${ESC}${cursorRow};${cursorCol}H`;
}

export function render(screen: Screen, cols: number, rows: number): string {
  return screen.kind === "agent" ? renderAgent(screen, cols, rows) : screen.text + screen.input;
}

const CLAUDE = "38;5;209";
const CODEX = "38;5;250";
const OPENCODE = "38;5;214";

export function claudeScreen(transcript: string[]): AgentScreen {
  return {
    kind: "agent",
    accent: CLAUDE,
    input: "",
    footer: "⏵⏵ accept edits on (shift+tab to cycle)",
    transcript: [
      `${sgr(CLAUDE, "✻")} Welcome to ${bold("Claude Code")}!`,
      dim("  /help for help, /status for your setup"),
      "",
      ...transcript,
    ],
  };
}

export function codexScreen(transcript: string[]): AgentScreen {
  return {
    kind: "agent",
    accent: CODEX,
    input: "",
    footer: "⏎ send   ⌃J newline   ⌃C quit",
    transcript: [`${bold(">_ OpenAI Codex")} ${dim("(v0.63.0)")}`, dim("  model: gpt-5-codex high"), "", ...transcript],
  };
}

export function opencodeScreen(transcript: string[]): AgentScreen {
  return {
    kind: "agent",
    accent: OPENCODE,
    input: "",
    footer: "build  claude-sonnet-4  ctrl+p commands",
    transcript: [`${sgr(OPENCODE, "opencode")} ${dim("v1.0.12")}`, "", ...transcript],
  };
}

export const tool = (name: string, arg: string) => `${sgr("38;5;114", "⏺")} ${bold(name)}(${arg})`;
export const said = (text: string) => `${sgr("37", "⏺")} ${text}`;
export const result = (first: string, ...rest: string[]) => [
  `  ${dim("⎿")}  ${first}`,
  ...rest.map((line) => `     ${line}`),
];
export const asked = (text: string) => `${dim(">")} ${text}`;
export const pass = (file: string, tests: number) => `${sgr("30;42", " PASS ")} ${file} ${dim(`(${tests} tests)`)}`;
export const fail = (file: string) => `${sgr("30;41", " FAIL ")} ${file}`;

export function shellScreen(user: string, host: string, cwd: string, history: [string, string[]][]): ShellScreen {
  const prompt = `${sgr("1;32", `${user}@${host}`)}:${sgr("1;34", cwd)}$ `;
  const text = history.map(([command, output]) => [prompt + command, ...output].join("\r\n")).join("\r\n");
  return { kind: "shell", prompt, input: "", text: (text ? `${text}\r\n` : "") + prompt };
}
