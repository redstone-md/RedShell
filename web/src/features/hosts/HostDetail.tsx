import { useMutation, useQueryClient } from "@tanstack/react-query";
import { type SubmitEvent, useState } from "react";
import { useParams } from "react-router";
import { ApiRequestError } from "../../api/http";
import { keys, useApi, useHosts } from "../../api/queries";
import type { SshHost } from "../../api/types";
import { Button } from "../../components/Button";
import { Confirm } from "../../components/Dialog";
import { Field } from "../../components/Field";
import { ButtonRow, Group, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { useNav } from "../../lib/nav";
import { toast } from "../../state/ui";

type Draft = Record<"name" | "host" | "user" | "port" | "identity_file" | "jump_host" | "group", string>;

const FIELDS: { key: keyof Draft; label: string; mono?: boolean; inputMode?: "numeric" }[] = [
  { key: "name", label: "Name" },
  { key: "host", label: "Host", mono: true },
  { key: "user", label: "User", mono: true },
  { key: "port", label: "Port", mono: true, inputMode: "numeric" },
  { key: "identity_file", label: "Identity file", mono: true },
  { key: "jump_host", label: "Jump host", mono: true },
  { key: "group", label: "Group" },
];

const toDraft = (host: SshHost | undefined): Draft => ({
  name: host?.name ?? "",
  host: host?.host ?? "",
  user: host?.user ?? "",
  port: host?.port ? String(host.port) : "",
  identity_file: host?.identity_file ?? "",
  jump_host: host?.jump_host ?? "",
  group: host?.group ?? "",
});

const fromDraft = (draft: Draft): SshHost => ({
  name: draft.name.trim(),
  host: draft.host.trim(),
  user: draft.user.trim() || null,
  port: draft.port ? Number(draft.port) : null,
  identity_file: draft.identity_file.trim() || null,
  jump_host: draft.jump_host.trim() || null,
  group: draft.group.trim() || null,
  origin: "redshell",
});

function HostForm({ host }: { host?: SshHost }) {
  const api = useApi();
  const client = useQueryClient();
  const nav = useNav();
  const [draft, setDraft] = useState(() => toDraft(host));
  const [removing, setRemoving] = useState(false);
  const ready = draft.name.trim() !== "" && draft.host.trim() !== "";

  const save = useMutation({
    mutationFn: () => api.hosts.save(fromDraft(draft), host?.name ?? null),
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
      <form id="host-form" className="flex flex-col gap-3 px-4 pt-2" onSubmit={onSubmit}>
        {FIELDS.map(({ key, label, mono, inputMode }) => (
          <Field
            key={key}
            label={label}
            mono={mono}
            inputMode={inputMode}
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            value={draft[key]}
            onChange={(event) => setDraft({ ...draft, [key]: event.target.value })}
            required={key === "name" || key === "host"}
          />
        ))}
        {save.isError && (
          <p role="alert" className="text-footnote text-destructive">
            {save.error instanceof ApiRequestError ? save.error.message : "Couldn't save the host. Try again."}
          </p>
        )}
      </form>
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
    <div className="px-4 pt-2 pb-4">
      <Button variant="primary" size="large" className="w-full" pending={connect.isPending} onClick={() => connect.mutate()}>
        Connect
      </Button>
    </div>
  );
}

/** A host from ~/.ssh/config: read-only values, no remove. */
function ImportedHost({ host }: { host: SshHost }) {
  const values = toDraft(host);
  return (
    <Screen title={host.name} back="/hosts">
      <Connect host={host} />
      <Section footnote="This host comes from ~/.ssh/config on the server.">
        <Group>
          {FIELDS.map(({ key, label, mono }) =>
            values[key] ? <Row key={key} label={label} value={mono ? <span className="font-mono text-mono-body">{values[key]}</span> : values[key]} /> : null,
          )}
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
        <p className="px-5 pt-4 text-body text-muted-foreground">This host no longer exists.</p>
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
