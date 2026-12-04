import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useState } from "react";
import { keys, useAccount, useApi, useBrowsers, useDevices, useHosts, useInfo } from "../../api/queries";
import { Confirm } from "../../components/Dialog";
import { ButtonRow, Group, LinkRow, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { Segmented } from "../../components/Segmented";
import { Switch } from "../../components/Switch";
import { isUserCancel } from "../../lib/cancel";
import { shortHost } from "../../lib/platform";
import { type PushState, usePushStatus } from "../../pwa/push";
import { type Appearance, usePrefs } from "../../state/prefs";
import type { Account } from "../../api/types";
import { FontStepper } from "./FontStepper";

const APPEARANCE = [
  { value: "system", label: "System" },
  { value: "dark", label: "Dark" },
  { value: "light", label: "Light" },
] as const satisfies readonly { value: Appearance; label: string }[];

const PUSH_LABEL: Record<PushState, string> = {
  on: "On",
  off: "Off",
  blocked: "Blocked",
  install: "Install first",
  unsupported: "Unavailable",
};

function passkeyOnlyNote(account: Account): string {
  const { passkey_only: on, passkeys, passkeys_available: available } = account;
  if (on) return "Password sign-in is turned off for this account.";
  if (!available) return "Passkeys need this server at an https address.";
  if (passkeys === 0) return "Add a passkey to turn this on.";
  return "Turn this on to sign in only with passkeys.";
}

function AccountSection() {
  const api = useApi();
  const client = useQueryClient();
  const account = useAccount();
  const [confirming, setConfirming] = useState(false);
  const passkeyOnly = account.data?.passkey_only ?? false;
  const count = account.data?.passkeys;

  const setPasskeyOnly = useMutation({
    mutationFn: (enabled: boolean) => api.account.setPasskeyOnly(enabled),
    onSuccess: async (next) => {
      client.setQueryData(keys.account, next);
      setConfirming(false);
      // Turning it on signed out the password's other sign-ins.
      if (next.passkey_only) {
        await Promise.all([client.invalidateQueries({ queryKey: keys.devices }), client.invalidateQueries({ queryKey: keys.browsers })]);
      }
    },
  });

  return (
    <Section title="Account" footnote={account.data && passkeyOnlyNote(account.data)}>
      <Group>
        <Row label="Username" value={account.data?.username ?? ""} />
        <LinkRow to="/settings/passkeys" label="Passkeys" value={account.data?.passkeys_available === false ? "Off" : count} />
        <LinkRow to="/settings/password" label="Password" value={passkeyOnly ? "Off" : undefined} />
        <Row
          as="label"
          label="Passkey-only sign-in"
          trailing={
            <Switch
              checked={passkeyOnly}
              disabled={!account.data || (!passkeyOnly && !count) || setPasskeyOnly.isPending}
              onCheckedChange={(on) => (on ? setConfirming(true) : setPasskeyOnly.mutate(false))}
            />
          }
        />
      </Group>
      {confirming && (
        <Confirm
          title="Turn off password sign-in?"
          body="You'll sign in only with your passkeys, and other browsers and devices that signed in with your password are signed out. Keep at least two passkeys in case you lose a device."
          confirmLabel="Turn off"
          confirmVariant="primary"
          pending={setPasskeyOnly.isPending}
          error={setPasskeyOnly.isError && !isUserCancel(setPasskeyOnly.error) ? "Couldn't change it. Try again." : null}
          onConfirm={() => setPasskeyOnly.mutate(true)}
          onCancel={() => setConfirming(false)}
        />
      )}
    </Section>
  );
}

function ServerSection() {
  const devices = useDevices();
  const browsers = useBrowsers();
  const hosts = useHosts();
  const push = usePushStatus();
  const deviceCount = devices.data && browsers.data ? devices.data.length + browsers.data.length : undefined;
  return (
    <Section title="This server">
      <Group>
        <LinkRow to="/settings/devices" label="Devices" value={deviceCount} />
        <LinkRow to="/settings/notifications" label="Notifications" value={push.data ? PUSH_LABEL[push.data.state] : undefined} />
        <LinkRow to="/hosts" label="SSH hosts" value={hosts.data?.length} />
      </Group>
    </Section>
  );
}

function AppearanceSection() {
  const appearance = usePrefs((prefs) => prefs.appearance);
  const setAppearance = usePrefs((prefs) => prefs.setAppearance);
  const screenReader = usePrefs((prefs) => prefs.screenReader);
  const setScreenReader = usePrefs((prefs) => prefs.setScreenReader);
  return (
    <Section title="Appearance">
      <Group>
        <div role="listitem" className="px-4 py-2">
          <Segmented label="Appearance" options={APPEARANCE} value={appearance} onChange={setAppearance} />
        </div>
        <Row label="Terminal font size" trailing={<FontStepper />} />
        <Row as="label" label="Screen reader mode" trailing={<Switch checked={screenReader} onCheckedChange={setScreenReader} />} />
      </Group>
    </Section>
  );
}

function SignOut() {
  const api = useApi();
  const client = useQueryClient();
  const [confirming, setConfirming] = useState(false);
  const signOut = useMutation({
    mutationFn: api.auth.signOut,
    onSuccess: () => {
      client.clear();
      client.setQueryData(keys.me, null);
    },
  });
  return (
    <Section>
      <Group>
        <ButtonRow label="Sign out" tone="destructive" onClick={() => setConfirming(true)} />
      </Group>
      {confirming && (
        <Confirm
          title={`Sign out of ${shortHost(api.host)}?`}
          confirmLabel="Sign out"
          pending={signOut.isPending}
          error={signOut.isError ? "Couldn't sign out. Try again." : null}
          onConfirm={() => signOut.mutate()}
          onCancel={() => setConfirming(false)}
        />
      )}
    </Section>
  );
}

/** Settings (§4.8). */
export function Settings() {
  const api = useApi();
  const info = useInfo();
  return (
    <Screen title="Settings" back="/">
      <div className="pt-2">
        <AccountSection />
        <ServerSection />
        <AppearanceSection />
        <SignOut />
        <p className="mt-6 px-5 text-center text-footnote text-muted-foreground">
          RedShell Server {info.data?.version} · <span className="font-mono">{api.host}</span>
        </p>
      </div>
    </Screen>
  );
}
