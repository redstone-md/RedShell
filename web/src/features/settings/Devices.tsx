import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { useParams } from "react-router";
import { keys, useApi, useBrowsers, useDevices } from "../../api/queries";
import { Confirm } from "../../components/Dialog";
import { ButtonRow, Footnote, Group, LinkRow, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { isUserCancel } from "../../lib/cancel";
import { useNow } from "../../lib/hooks";
import { useNav } from "../../lib/nav";
import { longAge } from "../../lib/time";
import { toast } from "../../state/ui";

/** A signed-in desktop app (bearer token) or browser (session cookie), as one list row. */
interface SignedIn {
  kind: "device" | "browser";
  id: number;
  name: string;
  lastSeen: number;
  created: number;
  ip: string | null;
  current: boolean;
}

function useSignedIn(): { list: SignedIn[]; loaded: boolean } {
  const devices = useDevices();
  const browsers = useBrowsers();
  const list: SignedIn[] = [
    ...(browsers.data ?? []).map((b) => ({
      kind: "browser" as const,
      id: b.id,
      name: b.name,
      lastSeen: b.last_seen_at,
      created: b.created_at,
      ip: b.last_ip,
      current: b.current,
    })),
    ...(devices.data ?? []).map((d) => ({
      kind: "device" as const,
      id: d.id,
      name: `${d.name} · RedShell desktop`,
      lastSeen: d.last_seen_at,
      created: d.created_at,
      ip: d.last_ip,
      current: d.current,
    })),
  ].sort((a, b) => Number(b.current) - Number(a.current) || b.lastSeen - a.lastSeen);
  return { list, loaded: devices.isSuccess && browsers.isSuccess };
}

/** Settings → Devices: every browser and desktop signed in to this server. */
export function Devices() {
  const { list } = useSignedIn();
  const now = useNow();
  return (
    <Screen title="Devices" back="/settings">
      <div className="pt-2">
        <Section footnote="To sign in to RedShell on a computer, choose Pair with browser there, then tap Pair a device here.">
          <Group>
            {list.map((item) => (
              <LinkRow
                key={`${item.kind}-${item.id}`}
                to={`/settings/devices/${item.kind}/${item.id}`}
                label={item.name}
                subtitle={item.current ? "This device" : `Last seen ${longAge(item.lastSeen, now)}`}
              />
            ))}
          </Group>
        </Section>
        <Section>
          <Group>
            <LinkRow to="/pair" label="Pair a device" />
          </Group>
        </Section>
      </div>
    </Screen>
  );
}

/** One device: when it was added and seen, and Revoke. */
export function DeviceDetail() {
  const { kind, id } = useParams();
  const api = useApi();
  const client = useQueryClient();
  const nav = useNav();
  const now = useNow();
  const { list, loaded } = useSignedIn();
  const [confirming, setConfirming] = useState(false);
  const item = list.find((d) => d.kind === kind && String(d.id) === id);

  const revoke = useMutation({
    mutationFn: (target: SignedIn) => (target.kind === "device" ? api.account.revokeDevice(target.id) : api.account.revokeBrowser(target.id)),
    onSuccess: async () => {
      await client.invalidateQueries({ queryKey: keys.devices });
      await client.invalidateQueries({ queryKey: keys.browsers });
      toast("Device signed out", "done");
      nav.back("/settings/devices");
    },
  });

  if (!item) {
    return (
      <Screen title="Device" back="/settings/devices">
        {loaded && <Footnote className="pt-4 text-center">This device is no longer signed in.</Footnote>}
      </Screen>
    );
  }

  return (
    <Screen title={item.name} back="/settings/devices">
      <div className="pt-2">
        <Section>
          <Group>
            <Row label="Last seen" value={item.current ? "Now" : longAge(item.lastSeen, now)} />
            <Row label="Signed in" value={longAge(item.created, now)} />
            {item.ip && <Row label="Address" value={<span className="font-mono text-mono-body">{item.ip}</span>} />}
          </Group>
        </Section>
        {!item.current && (
          <Section>
            <Group>
              <ButtonRow label="Revoke" tone="destructive" onClick={() => setConfirming(true)} />
            </Group>
          </Section>
        )}
      </div>
      {confirming && (
        <Confirm
          title={`Sign out ${item.name}?`}
          body="It has to sign in again to reach this server."
          confirmLabel="Revoke"
          pending={revoke.isPending}
          error={revoke.isError && !isUserCancel(revoke.error) ? "Couldn't revoke it. Try again." : null}
          onConfirm={() => revoke.mutate(item)}
          onCancel={() => setConfirming(false)}
        />
      )}
    </Screen>
  );
}
