import { type SubmitEvent, useId, useState } from "react";
import type { ForwardKind, PortForward } from "../../api/types";
import { Button } from "../../components/Button";
import { ButtonRow, FieldRow, Footnote, Group, Row } from "../../components/List";
import { Segmented } from "../../components/Segmented";
import { Sheet, SheetHeader } from "../../components/Sheet";
import { Switch } from "../../components/Switch";
import { FORWARD_KINDS, optionalText, parsePort } from "../../lib/hosts";
import { MAX_LENGTH } from "../../lib/limits";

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

interface ForwardSheetProps {
  /** The forward being edited, or `null` for a new one. */
  forward: PortForward | null;
  onSave: (forward: PortForward) => void;
  onRemove?: () => void;
  /** The sheet finished closing, whatever closed it. */
  onClosed: () => void;
}

/**
 * Adds or edits one port forward of a host, in a page sheet like New session: Cancel, the title
 * and Done above the kind, the ports and the target, then the label and auto-start.
 */
export function ForwardSheet({ forward, onSave, onRemove, onClosed }: ForwardSheetProps) {
  const [open, setOpen] = useState(true);
  const [draft, setDraft] = useState(() => toDraft(forward));
  const titleId = useId();
  const formId = useId();
  const set = <K extends keyof Draft>(key: K, value: Draft[K]) => setDraft({ ...draft, [key]: value });
  const result = fromDraft(draft);
  const kind = KINDS[draft.kind];
  const close = () => setOpen(false);

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    if (!result) return;
    onSave(result);
    close();
  };

  const row = (key: "label" | "bindAddress" | "bindPort" | "targetHost" | "targetPort", label: string, placeholder: string) => {
    const port = key === "bindPort" || key === "targetPort";
    return (
      <FieldRow
        label={label}
        mono={key !== "label"}
        inputMode={port ? "numeric" : undefined}
        maxLength={port ? MAX_LENGTH.port : MAX_LENGTH.hostName}
        placeholder={placeholder}
        form={formId}
        value={draft[key]}
        onChange={(event) => set(key, event.target.value)}
      />
    );
  };

  return (
    <Sheet open={open} onDismiss={close} onClosed={onClosed} labelledBy={titleId} size="page" wideWidth={520}>
      <SheetHeader
        id={titleId}
        title={forward ? "Port forward" : "New port forward"}
        onCancel={close}
        action={
          <Button variant="ghost" type="submit" form={formId} disabled={!result}>
            Done
          </Button>
        }
      />
      <form id={formId} onSubmit={onSubmit} className="min-h-0 flex-1 overflow-y-auto overscroll-contain pt-1 pb-[calc(var(--safe-bottom)+1.5rem)]">
        <Segmented label="Kind" className="mx-4" options={FORWARD_KINDS} value={draft.kind} onChange={(next) => set("kind", next)} />
        <section className="mt-6">
          <Group>
            {row("bindPort", kind.bind, "5432")}
            {kind.target && row("targetHost", "Destination", "localhost")}
            {kind.target && row("targetPort", "Port", "5432")}
          </Group>
          <Footnote>{kind.note}</Footnote>
        </section>
        <section className="mt-6">
          <Group>
            {row("bindAddress", "Bind address", "localhost")}
            {row("label", "Label", "Postgres")}
            <Row as="label" label="Start on connect" trailing={<Switch checked={draft.autoStart} onCheckedChange={(on) => set("autoStart", on)} />} />
          </Group>
        </section>
        {onRemove && (
          <section className="mt-6">
            <Group>
              <ButtonRow
                label="Remove forward"
                tone="destructive"
                onClick={() => {
                  onRemove();
                  close();
                }}
              />
            </Group>
          </section>
        )}
      </form>
    </Sheet>
  );
}
