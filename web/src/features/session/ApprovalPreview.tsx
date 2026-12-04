import { Fragment, useState } from "react";
import type { Approval } from "../../api/types";
import { Button } from "../../components/Button";
import { cx, displayPath } from "../../lib/platform";
import type { Hunk } from "../../lib/diff";
import { approvalPreview, type PreviewField } from "../../lib/preview";

const COMMAND_LINES = 8;
const NEW_FILE_LINES = 40;
const FIELD_LINES = 4;

// No ligatures: a preview shows the characters that will run or be written ("=>", not "⇒").
const block = "rounded-md bg-sunken font-mono text-mono-body text-foreground [font-variant-ligatures:none]";
/** Wraps with a 2-character hanging indent, never scrolling sideways. */
const hanging = "whitespace-pre-wrap break-words pl-[2ch] -indent-[2ch]";

function ShowAll({ onClick, label = "Show all" }: { onClick: () => void; label?: string }) {
  return (
    <Button variant="ghost" className="mt-1 min-h-9 w-full font-sans text-footnote" onClick={onClick}>
      {label}
    </Button>
  );
}

function CommandBlock({ command }: { command: string }) {
  const [all, setAll] = useState(false);
  const lines = command.split("\n");
  const clipped = !all && lines.length > COMMAND_LINES;
  return (
    <div className={cx(block, "p-3")}>
      <pre className={cx(hanging, "font-mono")}>
        <span className="text-muted-foreground">$ </span>
        {clipped ? lines.slice(0, COMMAND_LINES).join("\n") : command}
      </pre>
      {clipped && <ShowAll onClick={() => setAll(true)} />}
    </div>
  );
}

/** The hunks cut to their first `limit` lines ("Show all 212 lines" shows the rest). */
function firstLines(hunks: Hunk[], limit: number): Hunk[] {
  const out: Hunk[] = [];
  let left = limit;
  for (const hunk of hunks) {
    if (left <= 0) break;
    out.push(hunk.slice(0, left));
    left -= hunk.length;
  }
  return out;
}

/**
 * The line the preview opens at, one line of context above the first change; `null` when that is
 * the first line anyway (a new file), so the preview opens at its top.
 */
function anchorLine(hunks: Hunk[]): number | null {
  const first = hunks[0]?.findIndex((line) => line.kind !== "context") ?? -1;
  return first > 1 ? first - 1 : null;
}

function DiffBlock({ approval }: { approval: Approval }) {
  const preview = approvalPreview(approval);
  const [all, setAll] = useState(false);
  if (preview.kind !== "diff") return null;
  const total = preview.hunks.reduce((sum, hunk) => sum + hunk.length, 0);
  const limit = preview.newFile && !all ? NEW_FILE_LINES : Infinity;
  const hunks = firstLines(preview.hunks, limit);
  const anchor = anchorLine(hunks);

  return (
    // `overflow-clip`, not hidden: the file header stays stuck to the top of the sheet's scroller.
    <div className={cx(block, "overflow-clip")}>
      <div data-preview-header className="sticky top-0 z-10 flex h-9 items-center gap-3 border-b border-border bg-sunken px-3">
        <span className="truncate-start min-w-0 flex-1">
          <bdi>{preview.newFile ? "New file" : displayPath(preview.path)}</bdi>
        </span>
        <span className="shrink-0 tabular">
          {preview.added > 0 && <span className="text-diff-add-fg">+{preview.added}</span>}
          {preview.removed > 0 && <span className="ml-2 text-diff-del-fg">−{preview.removed}</span>}
        </span>
      </div>
      {preview.newFile && <p className="truncate-start border-b border-border px-3 py-1.5 text-muted-foreground"><bdi>{displayPath(preview.path)}</bdi></p>}
      <div className="py-1">
        {hunks.map((hunk, h) => {
          return (
            <div key={h}>
              {h > 0 && (
                <div aria-hidden className="flex h-6 items-center justify-center text-muted-foreground">
                  ⋯
                </div>
              )}
              {hunk.map((line, i) => {
                const sign = line.kind === "add" ? "+" : line.kind === "del" ? "−" : " ";
                return (
                  <div
                    key={i}
                    data-preview-anchor={h === 0 && i === anchor ? "" : undefined}
                    className={cx(
                      "flex px-3",
                      line.kind === "add" && "bg-diff-add-bg",
                      line.kind === "del" && "bg-diff-del-bg",
                    )}
                  >
                    <span
                      aria-hidden
                      className={cx("w-[2ch] shrink-0", line.kind === "add" ? "text-diff-add-fg" : "text-diff-del-fg")}
                    >
                      {sign}
                    </span>
                    <span className={cx("min-w-0 flex-1", hanging)}>
                      <span className="sr-only">{line.kind === "add" ? "Added: " : line.kind === "del" ? "Removed: " : ""}</span>
                      {line.text || " "}
                    </span>
                  </div>
                );
              })}
            </div>
          );
        })}
      </div>
      {total > limit && <ShowAll label={`Show all ${total} lines`} onClick={() => setAll(true)} />}
    </div>
  );
}

/** A URL or path that may break after each "/", rather than in the middle of a name. */
function BreakAfterSlashes({ text }: { text: string }) {
  const parts = text.split("/");
  return parts.map((part, i) => (
    <Fragment key={i}>
      {part}
      {i < parts.length - 1 && (
        <>
          /<wbr />
        </>
      )}
    </Fragment>
  ));
}

function FieldValue({ field }: { field: PreviewField }) {
  const [all, setAll] = useState(false);
  const long = field.value.split("\n").length > FIELD_LINES || field.value.length > 200;
  return (
    <dd>
      <p
        className={cx(
          "break-words whitespace-pre-wrap",
          field.prose ? "font-sans text-body" : "font-mono",
          long && !all && "line-clamp-4",
        )}
      >
        {field.prose ? field.value : <BreakAfterSlashes text={field.value} />}
      </p>
      {long && !all && <ShowAll onClick={() => setAll(true)} />}
    </dd>
  );
}

function FieldsBlock({ fields }: { fields: PreviewField[] }) {
  return (
    <dl className={cx(block, "flex flex-col gap-3 p-3")}>
      {fields.map((field) => (
        <div key={field.label}>
          <dt className="font-sans text-footnote text-muted-foreground">{field.label}</dt>
          <FieldValue field={field} />
        </div>
      ))}
    </dl>
  );
}

/**
 * The preview of §3.9: a command, a diff, or the tool's input as keys and values. A diff marks
 * the line to open at (`data-preview-anchor`) and its sticky file header (`data-preview-header`).
 */
export function ApprovalPreview({ approval }: { approval: Approval }) {
  const preview = approvalPreview(approval);
  switch (preview.kind) {
    case "command":
      return <CommandBlock command={preview.command} />;
    case "diff":
      return <DiffBlock approval={approval} />;
    case "fields":
      return <FieldsBlock fields={preview.fields} />;
  }
}
