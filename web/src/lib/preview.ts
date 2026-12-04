import type { Approval, JsonValue } from "../api/types";
import { countChanges, diffHunks, type Hunk } from "./diff";

/** What an approval sheet shows, by tool (§3.9 of the visual contract). */
export type ApprovalPreview =
  | { kind: "command"; command: string }
  | { kind: "diff"; path: string; newFile: boolean; hunks: Hunk[]; added: number; removed: number }
  | { kind: "fields"; fields: PreviewField[] };

/** One key of another tool's input: "URL" and its value, prose set as language, data as mono. */
export interface PreviewField {
  label: string;
  value: string;
  prose: boolean;
}

const ACRONYMS = new Set(["api", "html", "http", "id", "json", "pr", "ssh", "uri", "url"]);

/** `url` → "URL", `file_path` → "File path", `maxResults` → "Max results". */
export function humanizeKey(key: string): string {
  const words = key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[\s_-]+/)
    .filter(Boolean)
    .map((word) => word.toLowerCase());
  return words
    .map((word, i) => (ACRONYMS.has(word) ? word.toUpperCase() : i === 0 ? word.charAt(0).toUpperCase() + word.slice(1) : word))
    .join(" ");
}

/** A sentence for a person (a prompt, a question), not a path, URL, command or JSON. */
export function isProse(value: string): boolean {
  return value.trim().split(/\s+/).length >= 3 && !/[{}[\]<>=;$|`\\]/.test(value) && !/^[/~]/.test(value);
}

type JsonObject = { [key: string]: JsonValue };

const isObject = (value: JsonValue): value is JsonObject =>
  typeof value === "object" && value !== null && !Array.isArray(value);

function stringField(input: JsonObject, key: string): string | null {
  const value = input[key];
  return typeof value === "string" ? value : null;
}

function show(value: JsonValue): string {
  return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

function edits(input: JsonObject): { old_string: string; new_string: string }[] {
  const list = input.edits;
  if (!Array.isArray(list)) return [];
  return list.filter(isObject).map((edit) => ({
    old_string: stringField(edit, "old_string") ?? "",
    new_string: stringField(edit, "new_string") ?? "",
  }));
}

export function approvalPreview(approval: Approval): ApprovalPreview {
  const input: JsonObject = isObject(approval.input) ? approval.input : {};
  const path = stringField(input, "file_path") ?? stringField(input, "notebook_path");
  const command = stringField(input, "command");

  if (approval.tool === "Bash" && command !== null) return { kind: "command", command };

  if (path !== null && (approval.tool === "Edit" || approval.tool === "MultiEdit" || approval.tool === "Write")) {
    const pairs =
      approval.tool === "Write"
        ? [{ old_string: "", new_string: stringField(input, "content") ?? "" }]
        : approval.tool === "Edit"
          ? [{ old_string: stringField(input, "old_string") ?? "", new_string: stringField(input, "new_string") ?? "" }]
          : edits(input);
    const hunks = pairs.flatMap((pair) =>
      pair.old_string === "" ? [pair.new_string.split("\n").map((text) => ({ kind: "add" as const, text }))] : diffHunks(pair.old_string, pair.new_string),
    );
    return { kind: "diff", path, newFile: approval.tool === "Write", hunks, ...countChanges(hunks) };
  }

  const fields = Object.entries(input)
    .filter(([key]) => key !== "description")
    .map(([key, value]) => {
      const text = show(value);
      return { label: humanizeKey(key), value: text, prose: isProse(text) };
    });
  return { kind: "fields", fields };
}

/** "Claude wants to run", "wants to edit", "wants to use mcp__github__create_issue". */
export function approvalVerb(tool: string): string {
  switch (tool) {
    case "Bash":
      return "run";
    case "Edit":
    case "MultiEdit":
    case "NotebookEdit":
      return "edit";
    case "Write":
      return "create";
    case "WebFetch":
      return "fetch";
    default:
      return `use ${tool}`;
  }
}

/**
 * What "Always allow" adds, from Claude Code's `permission_suggestions`: `npm ci:*` for a Bash
 * rule, `Edit(src/**)` for another tool, a folder for `addDirectories`, a mode for `setMode`.
 * `null` when the request offers none (then there is no "Always allow").
 */
export function suggestionLabel(approval: Approval): string | null {
  const suggestions = approval.permission_suggestions;
  if (!Array.isArray(suggestions) || suggestions.length === 0) return null;
  const labels = suggestions.filter(isObject).flatMap((suggestion) => {
    const rules = suggestion.rules;
    if (Array.isArray(rules)) {
      return rules.filter(isObject).map((rule) => {
        const tool = stringField(rule, "toolName") ?? approval.tool;
        const content = stringField(rule, "ruleContent");
        if (!content) return tool;
        return tool === "Bash" && approval.tool === "Bash" ? content : `${tool}(${content})`;
      });
    }
    const directories = suggestion.directories;
    if (Array.isArray(directories)) return directories.filter((d): d is string => typeof d === "string");
    const mode = stringField(suggestion, "mode");
    return mode ? [mode] : [];
  });
  return labels.join(", ");
}
