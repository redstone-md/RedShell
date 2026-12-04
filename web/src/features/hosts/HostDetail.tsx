import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Plus, Server } from "lucide-react";
import { type SubmitEvent, useId, useState } from "react";
import { useParams } from "react-router";
import { ApiRequestError } from "../../api/http";
import { keys, useApi, useHosts } from "../../api/queries";
import type { PortForward, SshHost } from "../../api/types";
import { Button } from "../../components/Button";
import { Confirm } from "../../components/Dialog";
import { EmptyState } from "../../components/EmptyState";
import { InlineError } from "../../components/InlineError";
import { ButtonRow, FieldRow, Footnote, Group, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { Switch } from "../../components/Switch";
import { describeForward, optionalText, parsePort } from "../../lib/hosts";
import { MAX_HOST_ENTRIES, MAX_LENGTH } from "../../lib/limits";
import { useNav } from "../../lib/nav";
import { toast } from "../../state/ui";
import { ForwardSheet } from "./ForwardSheet";

type TextKey = "name" | "host" | "user" | "port" | "identity_file" | "jump_host" | "group" | "startup_command";

interface Draft extends Record<TextKey, string> {
  forward_agent: boolean;
  forwards: PortForward[];
}

interface FieldSpec {
  key: TextKey;
  label: string;
  placeholder: string;
  mono?: boolean;
  inputMode?: "numeric";
  maxLength: number;
}

/** The fields, in the groups the form shows them in: who it is, how to reach it, and on connect. */
const IDENTITY: FieldSpec[] = [
  { key: "name", label: "Name", placeholder: "prod-api", maxLength: MAX_LENGTH.hostName },
  { key: "host", label: "Host", placeholder: "10.0.4.12", mono: true, maxLength: MAX_LENGTH.hostName },
];

const CONNECTION: FieldSpec[] = [
  { key: "user", label: "User", placeholder: "deploy", mono: true, maxLength: MAX_LENGTH.hostName },
  { key: "port", label: "Port", placeholder: "22", mono: true, inputMode: "numeric", maxLength: MAX_LENGTH.port },
  { key: "identity_file", label: "Identity file", placeholder: "~/.ssh/id_ed25519", mono: true, maxLength: MAX_LENGTH.hostCommand },
  { key: "jump_host", label: "Jump host", placeholder: "bastion", mono: true, maxLength: MAX_LENGTH.hostName },
  { key: "group", label: "Group", placeholder: "Production", maxLength: MAX_LENGTH.hostName },
];

const STARTUP: FieldSpec = { key: "startup_command", label: "Startup command", placeholder: "tmux attach", mono: true, maxLength: MAX_LENGTH.hostCommand };

const toDraft = (host: SshHost | undefined): Draft => ({
  name: host?.name ?? "",
  host: host?.host ?? "",
  user: host?.user ?? "",
  port: host?.port ? String(host.port) : "",
  identity_file: host?.identity_file ?? "",
  jump_host: host?.jump_host ?? "",
  group: host?.group ?? "",
  startup_command: host?.startup_command ?? "",
  forward_agent: host?.forward_agent ?? false,
  forwards: host?.forwards ?? [],
});

/**
 * The host to send: the saved one with the form's fields over it, so what the form does not show
 * (extra arguments, multiplexer, tags) survives an edit. Empty fields are left out.
 */
const fromDraft = (draft: Draft, saved: SshHost | undefined): SshHost => ({
  ...saved,
  name: draft.name.trim(),
  host: optionalText(draft.host),
  user: optionalText(draft.user),
  port: parsePort(draft.port) ?? undefined,
  identity_file: optionalText(draft.identity_file),
  jump_host: optionalText(draft.jump_host),
  group: optionalText(draft.group),
  startup_command: optionalText(draft.startup_command),
  forward_agent: draft.forward_agent || undefined,
  forwards: draft.forwards.length ? draft.forwards : undefined,
  origin: undefined,
});

/** Which forward the sheet edits: an index into the draft's, or a new one. */
type Editing = { index: number } | "new" | null;

/** Port forwards: kept by the server, run as tunnels by RedShell on the computer that connects. */
function Forwards({ forwards, onChange }: { forwards: PortForward[]; onChange: (forwards: PortForward[]) => void }) {
  const [editing, setEditing] = useState<Editing>(null);
  const current = editing !== null && editing !== "new" ? forwards[editing.index] : undefined;
  return (
    <Section
      title="Port forwards"
      footnote="RedShell on your computer runs these as tunnels while it is connected to this host. The server only keeps them."
    >
      <Group>
        {forwards.map((forward, index) => (
          <ButtonRow
            // Forwards have no id; their place in the list is what the sheet edits.
            key={index}
            label={forward.label ?? describeForward(forward)}
            subtitle={forward.label ? describeForward(forward) : forward.auto_start ? "Starts on connect" : undefined}
            monoSubtitle={Boolean(forward.label)}
            chevron
            onClick={() => setEditing({ index })}
          />
        ))}
        <ButtonRow icon={<Plus size={20} />} label="Add port forward" disabled={forwards.length >= MAX_HOST_ENTRIES} onClick={() => setEditing("new")} />
      </Group>
      {editing !== null && (
        <ForwardSheet
          forward={current ?? null}
          onSave={(forward) => onChange(current ? forwards.map((f) => (f === current ? forward : f)) : [...forwards, forward])}
          onRemove={current && (() => onChange(forwards.filter((f) => f !== current)))}
          onClosed={() => setEditing(null)}
        />
      )}
    </Section>
  );
}

function HostForm({ host }: { host?: SshHost }) {
  const api = useApi();
  const client = useQueryClient();
  const nav = useNav();
  const hostNote = useId();
  const portError = useId();
  const [draft, setDraft] = useState(() => toDraft(host));
  const [removing, setRemoving] = useState(false);
  const portValid = draft.port.trim() === "" || parsePort(draft.port) !== null;
  const ready = draft.name.trim() !== "" && portValid;

  const save = useMutation({
    mutationFn: () => api.hosts.save(fromDraft(draft, host), host?.name ?? null),
    onSuccess: async (saved) => {
      await client.invalidateQueries({ queryKey: keys.hosts });
      await client.invalidateQueries({ queryKey: keys.profiles });
      toast("Host saved", "done");
      nav.back(host ? `/hosts/${encodeURIComponent(saved.name)}` : "/hosts");
    },
  });
  const remove = useMutation({
    mutationFn: () => api.hosts.remove(host?.name ?? ""),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: keys.hosts });
      await client.invalidateQueries({ queryKey: keys.profiles });
      nav.back("/hosts");
    },
  });

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    if (ready) save.mutate();
  };

  const field = ({ key, label, placeholder, mono, inputMode, maxLength }: FieldSpec) => (
    <FieldRow
      key={key}
      label={label}
      placeholder={placeholder}
      mono={mono}
      inputMode={inputMode}
      maxLength={maxLength}
      form="host-form"
      value={draft[key]}
      onChange={(event) => setDraft({ ...draft, [key]: event.target.value })}
      aria-invalid={key === "port" && !portValid ? true : undefined}
      aria-describedby={key === "host" ? hostNote : key === "port" && !portValid ? portError : undefined}
      required={key === "name"}
    />
  );

  return (
    <Screen
      title={host ? host.name : "New host"}
      back="/hosts"
      actions={
        <Button variant="ghost" form="host-form" type="submit" disabled={!ready} pending={save.isPending}>
          Save
        </Button>
      }
    >
      {host && <Connect host={host} />}
      <form id="host-form" onSubmit={onSubmit} className={host ? undefined : "pt-2"}>
        <section>
          <Group>{IDENTITY.map(field)}</Group>
          <Footnote id={hostNote}>Leave Host empty to use the name as a ~/.ssh/config alias.</Footnote>
        </section>
        <section className="mt-6">
          <Group>{CONNECTION.map(field)}</Group>
          {!portValid && (
            <InlineError id={portError} className="mt-2 px-5">
              Use a port from 1 to 65535.
            </InlineError>
          )}
        </section>
      </form>
      <Section className="mt-6" title="On connect">
        <Group>
          <Row
            as="label"
            label="Forward SSH agent"
            trailing={<Switch checked={draft.forward_agent} onCheckedChange={(on) => setDraft({ ...draft, forward_agent: on })} />}
          />
          {field(STARTUP)}
        </Group>
      </Section>
      <Forwards forwards={draft.forwards} onChange={(forwards) => setDraft({ ...draft, forwards })} />
      {save.isError && (
        <InlineError alert className="mt-4 px-5">
          {save.error instanceof ApiRequestError ? save.error.message : "Couldn't save the host. Try again."}
        </InlineError>
      )}
      {host && (
        <Section className="mt-8">
          <Group>
            <ButtonRow label="Remove host" tone="destructive" onClick={() => setRemoving(true)} />
          </Group>
        </Section>
      )}
      {removing && host && (
        <Confirm
          title={`Remove ${host.name}?`}
          body="Sessions already running on it keep running."
          confirmLabel="Remove"
          pending={remove.isPending}
          error={remove.isError ? "Couldn't remove the host. Try again." : null}
          onConfirm={() => remove.mutate()}
          onCancel={() => setRemoving(false)}
        />
      )}
    </Screen>
  );
}

function Connect({ host }: { host: SshHost }) {
  const api = useApi();
  const nav = useNav();
  const connect = useMutation({
    mutationFn: () => api.sessions.create({ profile: `ssh:${host.name}` }),
    onSuccess: (session) => nav.forward(`/s/${encodeURIComponent(session.id)}`),
    onError: () => toast(`Couldn't connect to ${host.name}.`, "error"),
  });
  return (
    <div className="px-4 pt-2 pb-6">
      <Button variant="primary" size="large" className="w-full" pending={connect.isPending} onClick={() => connect.mutate()}>
        Connect
      </Button>
    </div>
  );
}

/** A host from ~/.ssh/config: the same rows, read-only, and no remove. */
function ImportedHost({ host }: { host: SshHost }) {
  const values = toDraft(host);
  return (
    <Screen title={host.name} back="/hosts">
      <Connect host={host} />
      <Section footnote="This host comes from ~/.ssh/config on the server.">
        <Group>
          {[...IDENTITY, ...CONNECTION, STARTUP].map(({ key, label, mono }) =>
            values[key] ? <Row key={key} label={label} value={mono ? <span className="font-mono">{values[key]}</span> : values[key]} /> : null,
          )}
          {values.forward_agent && <Row label="Forward SSH agent" value="On" />}
        </Group>
      </Section>
    </Screen>
  );
}

/** `/hosts/:name`: Connect, then the fields; read-only for imported hosts. */
export function HostDetail() {
  const { name } = useParams();
  const hosts = useHosts();
  const host = hosts.data?.find((h) => h.name === name);
  if (hosts.isPending) return <Screen title="" back="/hosts">{null}</Screen>;
  if (!host) {
    return (
      <Screen title="SSH host" back="/hosts">
        <EmptyState icon={<Server />} title="This host no longer exists" body="It was removed from the server's config." className="pt-[18vh]" />
      </Screen>
    );
  }
  if (host.origin === "ssh_config") return <ImportedHost host={host} />;
  return <HostForm key={host.name} host={host} />;
}

/** `/hosts/new`. */
export function NewHost() {
  return <HostForm />;
}
