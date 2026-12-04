import { type SubmitEvent, useState } from "react";
import type { ForwardKind, PortForward } from "../../api/types";
import { Button } from "../../components/Button";
import { Dialog } from "../../components/Dialog";
import { Field } from "../../components/Field";
import { Segmented } from "../../components/Segmented";
import { Switch } from "../../components/Switch";
import { FORWARD_KINDS, optionalText, parsePort } from "../../lib/hosts";

interface Draft {
  kind: ForwardKind;
  label: string;
  bindAddress: string;
  bindPort: string;
  targetHost: string;
  targetPort: string;
  autoStart: boolean;
}

const toDraft = (forward: PortForward | null): Draft => ({
  kind: forward?.kind ?? "local",
  label: forward?.label ?? "",
  bindAddress: forward?.bind_address ?? "",
  bindPort: forward ? String(forward.bind_port) : "",
  targetHost: forward?.target_host ?? "",
  targetPort: forward?.target_port ? String(forward.target_port) : "",
  autoStart: forward?.auto_start ?? false,
});

/** The forward a draft describes, or `null` while a port or the target is missing. */
function fromDraft(draft: Draft): PortForward | null {
  const bindPort = parsePort(draft.bindPort);
  if (bindPort === null) return null;
  const forward: PortForward = {
    kind: draft.kind,
    bind_port: bindPort,
    bind_address: optionalText(draft.bindAddress),
    label: optionalText(draft.label),
    auto_start: draft.autoStart || undefined,
  };
  if (draft.kind === "dynamic") return forward;
  const targetPort = parsePort(draft.targetPort);
  const targetHost = optionalText(draft.targetHost);
  return targetPort !== null && targetHost ? { ...forward, target_host: targetHost, target_port: targetPort } : null;
}

/** Where each kind listens, and what it does with a connection (ssh -L, -R and -D). */
const KINDS: Record<ForwardKind, { bind: string; target: boolean; note: string }> = {
  local: {
    bind: "Local port",
    target: true,
    note: "Connections to this port on your computer reach the destination through the host.",
  },
  remote: {
    bind: "Port on the host",
    target: true,
    note: "Connections to this port on the host reach the destination through your computer.",
  },
  dynamic: { bind: "Local port", target: false, note: "A SOCKS proxy on your computer that connects through the host." },
};

interface ForwardDialogProps {
  /** The forward being edited, or `null` for a new one. */
  forward: PortForward | null;
  onSave: (forward: PortForward) => void;
  onRemove?: () => void;
  onClose: () => void;
}

/** Adds or edits one port forward of a host: kind, ports, target, label and auto-start. */
export function ForwardDialog({ forward, onSave, onRemove, onClose }: ForwardDialogProps) {
  const [draft, setDraft] = useState(() => toDraft(forward));
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setDraft({ ...draft, [key]: value });
  const result = fromDraft(draft);
  const kind = KINDS[draft.kind];

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    if (result) onSave(result);
  };

  const text = (key: "label" | "bindAddress" | "bindPort" | "targetHost" | "targetPort", label: string, placeholder?: string) => (
    <Field
      label={label}
      mono={key !== "label"}
      inputMode={key === "bindPort" || key === "targetPort" ? "numeric" : undefined}
      placeholder={placeholder}
      autoCapitalize="none"
      autoCorrect="off"
      spellCheck={false}
      value={draft[key]}
      onChange={(event) => set(key, event.target.value)}
    />
  );

  return (
    <Dialog title={forward ? "Port forward" : "New port forward"} onClose={onClose}>
      <form className="flex flex-col gap-3" onSubmit={onSubmit}>
        <Segmented label="Kind" options={FORWARD_KINDS} value={draft.kind} onChange={(kind) => set("kind", kind)} />
        {text("bindPort", kind.bind)}
        {kind.target && (
          <div className="grid grid-cols-[1fr_7rem] gap-2">
            {text("targetHost", "Destination", "localhost")}
            {text("targetPort", "Port")}
          </div>
        )}
        <p className="text-footnote text-muted-foreground">{kind.note}</p>
        {text("bindAddress", "Bind address", "localhost")}
        {text("label", "Label")}
        <label className="flex min-h-12 items-center justify-between gap-3 text-body">
          Start on connect
          <Switch checked={draft.autoStart} onCheckedChange={(on) => set("autoStart", on)} />
        </label>
        <div className="grid grid-cols-2 gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button type="submit" variant="primary" disabled={!result}>
            Done
          </Button>
        </div>
        {onRemove && (
          <Button variant="destructive" onClick={onRemove}>
            Remove forward
          </Button>
        )}
      </form>
    </Dialog>
  );
}
