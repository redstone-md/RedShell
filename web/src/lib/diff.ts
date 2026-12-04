export type DiffLine = { kind: "context" | "add" | "del"; text: string };

/** Consecutive changes with up to `context` unchanged lines around them. */
export type Hunk = DiffLine[];

const CONTEXT = 3;

/** A line diff by longest common subsequence; edit previews are small enough for O(n·m). */
function diffLines(before: string[], after: string[]): DiffLine[] {
  const rows = before.length + 1;
  const cols = after.length + 1;
  const lcs = new Uint32Array(rows * cols);
  for (let i = before.length - 1; i >= 0; i--) {
    for (let j = after.length - 1; j >= 0; j--) {
      lcs[i * cols + j] =
        before[i] === after[j]
          ? (lcs[(i + 1) * cols + j + 1] ?? 0) + 1
          : Math.max(lcs[(i + 1) * cols + j] ?? 0, lcs[i * cols + j + 1] ?? 0);
    }
  }
  const out: DiffLine[] = [];
  let i = 0;
  let j = 0;
  while (i < before.length || j < after.length) {
    const a = before[i];
    const b = after[j];
    if (a !== undefined && a === b) {
      out.push({ kind: "context", text: a });
      i++;
      j++;
    } else if (b !== undefined && (a === undefined || (lcs[i * cols + j + 1] ?? 0) > (lcs[(i + 1) * cols + j] ?? 0))) {
      out.push({ kind: "add", text: b });
      j++;
    } else if (a !== undefined) {
      out.push({ kind: "del", text: a });
      i++;
    }
  }
  return out;
}

/** Splits a diff into hunks, dropping unchanged runs longer than the context on both sides. */
function toHunks(lines: DiffLine[]): Hunk[] {
  const changed = lines.flatMap((line, index) => (line.kind === "context" ? [] : [index]));
  const hunks: Hunk[] = [];
  let start = -1;
  let end = -1;
  for (const index of changed) {
    if (start === -1) {
      start = Math.max(0, index - CONTEXT);
    } else if (index - CONTEXT > end + 1) {
      hunks.push(lines.slice(start, end + 1));
      start = Math.max(0, index - CONTEXT);
    }
    end = Math.min(lines.length - 1, index + CONTEXT);
  }
  if (start !== -1) hunks.push(lines.slice(start, end + 1));
  return hunks;
}

export function diffHunks(before: string, after: string): Hunk[] {
  return toHunks(diffLines(before.split("\n"), after.split("\n")));
}

export function countChanges(hunks: Hunk[]): { added: number; removed: number } {
  let added = 0;
  let removed = 0;
  for (const line of hunks.flat()) {
    if (line.kind === "add") added++;
    else if (line.kind === "del") removed++;
  }
  return { added, removed };
}
