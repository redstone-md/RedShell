import { useState } from "react";
import type { Approval } from "../../api/types";
import { Button } from "../../components/Button";
import { cx, displayPath } from "../../lib/platform";
import type { Hunk } from "../../lib/diff";
import { approvalPreview } from "../../lib/preview";

const COMMAND_LINES = 8;
const NEW_FILE_LINES = 40;
const FIELD_LINES = 4;

const block = "rounded-md bg-sunken font-mono text-mono-body text-foreground";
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

function DiffBlock({ approval }: { approval: Approval }) {
  const preview = approvalPreview(approval);
  const [all, setAll] = useState(false);
  if (preview.kind !== "diff") return null;
  const total = preview.hunks.reduce((sum, hunk) => sum + hunk.length, 0);
  const limit = preview.newFile && !all ? NEW_FILE_LINES : Infinity;
  const hunks = firstLines(preview.hunks, limit);

  return (
    <div className={cx(block, "overflow-hidden")}>
      <div className="flex h-9 items-center gap-3 border-b border-border px-3">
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
                    <span className="min-w-0 flex-1 break-words whitespace-pre-wrap">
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

function FieldValue({ value }: { value: string }) {
  const [all, setAll] = useState(false);
  const long = value.split("\n").length > FIELD_LINES || value.length > 200;
  return (
    <dd>
      <p className={cx("font-mono break-words whitespace-pre-wrap", long && !all && "line-clamp-4")}>{value}</p>
      {long && !all && <ShowAll onClick={() => setAll(true)} />}
    </dd>
  );
}

function FieldsBlock({ fields }: { fields: [string, string][] }) {
  return (
    <dl className={cx(block, "flex flex-col gap-3 p-3")}>
      {fields.map(([key, value]) => (
        <div key={key}>
          <dt className="font-sans text-footnote text-muted-foreground">{key}</dt>
          <FieldValue value={value} />
        </div>
      ))}
    </dl>
  );
}

/** The preview of §3.9: a command, a diff, or the tool's input as keys and values. */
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
