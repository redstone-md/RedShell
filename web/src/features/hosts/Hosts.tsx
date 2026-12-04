import { Plus, Search, Server } from "lucide-react";
import { useState } from "react";
import { Link } from "react-router";
import { useApi, useHosts } from "../../api/queries";
import type { SshHost } from "../../api/types";
import { Button } from "../../components/Button";
import { EmptyState } from "../../components/EmptyState";
import { buttonClass, inputClass } from "../../components/styles";
import { Footnote, Group, LinkRow, SectionHeader } from "../../components/List";
import { Screen } from "../../components/Screen";
import { AgentTile } from "../../components/StateBadge";
import { useNav } from "../../lib/nav";
import { address } from "../../lib/hosts";
import { cx, shortHost } from "../../lib/platform";

/** Named groups alphabetically, then "Other", then the read-only hosts from ~/.ssh/config. */
function groupHosts(hosts: SshHost[]): [string, SshHost[]][] {
  const named = new Map<string, SshHost[]>();
  const other: SshHost[] = [];
  const imported: SshHost[] = [];
  for (const host of hosts) {
    if (host.origin === "ssh_config") imported.push(host);
    else if (host.group) named.set(host.group, [...(named.get(host.group) ?? []), host]);
    else other.push(host);
  }
  const byName = (a: SshHost, b: SshHost) => a.name.localeCompare(b.name);
  return [
    ...[...named].sort(([a], [b]) => a.localeCompare(b)).map(([group, list]): [string, SshHost[]] => [group, list.sort(byName)]),
    ...(other.length ? [["Other", other.sort(byName)] as [string, SshHost[]]] : []),
    ...(imported.length ? [["From ~/.ssh/config", imported.sort(byName)] as [string, SshHost[]]] : []),
  ];
}

/** SSH hosts (§4.7). */
export function Hosts() {
  const api = useApi();
  const hosts = useHosts();
  const nav = useNav();
  const [query, setQuery] = useState("");
  const needle = query.trim().toLowerCase();
  const visible = (hosts.data ?? []).filter((host) => !needle || `${host.name} ${address(host)}`.toLowerCase().includes(needle));
  const pi = shortHost(api.host);

  const add = (
    <Link to="/hosts/new" aria-label="Add host" className={buttonClass("ghost", "icon")}>
      <Plus size={22} aria-hidden />
    </Link>
  );

  if (hosts.isSuccess && hosts.data.length === 0) {
    return (
      <Screen title="SSH hosts" back="/settings" actions={add}>
        <EmptyState
          icon={<Server />}
          title="No SSH hosts yet"
          body={`Add one here, or add Host entries to ~/.ssh/config on ${pi}.`}
          className="pt-[18vh]"
        >
          <Button variant="primary" onClick={() => nav.forward("/hosts/new")}>
            Add host
          </Button>
        </EmptyState>
      </Screen>
    );
  }

  const groups = groupHosts(visible);
  return (
    <Screen title="SSH hosts" back="/settings" actions={add}>
      <div className="relative mx-4 mt-1">
        <Search size={18} className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted-foreground" aria-hidden />
        <input type="search" aria-label="Search hosts" placeholder="Search hosts" value={query} onChange={(e) => setQuery(e.target.value)} className={cx(inputClass, "pl-10")} />
      </div>
      {groups.map(([group, list]) => (
        <section key={group} className="mt-6">
          <SectionHeader>{group}</SectionHeader>
          <Group className="[--row-inset:3.75rem]">
            {list.map((host) => (
              <LinkRow
                key={host.name}
                to={`/hosts/${encodeURIComponent(host.name)}`}
                tile={<AgentTile kind="ssh" agent={null} />}
                label={host.name}
                subtitle={address(host)}
                monoSubtitle
              />
            ))}
          </Group>
          {group === "From ~/.ssh/config" && <Footnote>Edit these in ~/.ssh/config on {pi}.</Footnote>}
        </section>
      ))}
    </Screen>
  );
}
