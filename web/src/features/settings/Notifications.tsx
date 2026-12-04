import { Share } from "lucide-react";
import { useState } from "react";
import type { PushEvent, PushSubscriptionInfo } from "../../api/types";
import { Button } from "../../components/Button";
import { Confirm } from "../../components/Dialog";
import { ButtonRow, Group, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { Switch } from "../../components/Switch";
import { useNow } from "../../lib/hooks";
import { day } from "../../lib/time";
import {
  type PushState,
  useEnablePush,
  usePushStatus,
  useSetEvents,
  useTestPush,
  useUnsubscribe,
} from "../../pwa/push";
import { toast } from "../../state/ui";

const STATE: Record<PushState, { value: string; note?: string }> = {
  on: { value: "On" },
  off: { value: "Off" },
  blocked: { value: "Blocked", note: "Allow notifications for this site in your browser settings." },
  install: {
    value: "Install first",
    note: "On iPhone, notifications work once RedShell is on your Home Screen. Tap Share, then Add to Home Screen.",
  },
  unsupported: { value: "Unavailable", note: "This browser can't receive notifications." },
};

const EVENTS = [
  { event: "approval_requested", label: "Approvals" },
  { event: "needs_input", label: "Waiting for input" },
  { event: "finished", label: "Finished" },
  { event: "failed", label: "Failed" },
  { event: "notification", label: "Program notifications" },
] as const satisfies readonly { event: PushEvent; label: string }[];

/** The push service tells which browser a subscription belongs to. */
function browserOf(endpoint: string): string {
  const host = URL.parse(endpoint)?.hostname ?? "";
  if (host.endsWith("push.apple.com")) return "Safari";
  if (host.endsWith("mozilla.com")) return "Firefox";
  if (host.endsWith("notify.windows.com")) return "Edge";
  if (host.endsWith("googleapis.com")) return "Chrome";
  return host || "Browser";
}

/** The install hint for iPhone Safari: Share → Add to Home Screen. */
export function InstallHint() {
  return (
    <p className="flex items-center gap-2 text-body">
      <Share size={20} className="shrink-0 text-muted-foreground" aria-hidden />
      Share → Add to Home Screen
    </p>
  );
}

/** What this browser is sent, one switch per kind of event, kept on its server subscription. */
function EventSwitches({ subscription }: { subscription: PushSubscriptionInfo }) {
  const setEvents = useSetEvents();
  const toggle = (event: PushEvent, on: boolean) => {
    const events = on ? [...subscription.events, event] : subscription.events.filter((e) => e !== event);
    setEvents.mutate(
      { endpoint: subscription.endpoint, events },
      { onError: () => toast("Couldn't change notifications.", "error") },
    );
  };
  return (
    <Section title="Notify me about">
      <Group>
        {EVENTS.map(({ event, label }) => (
          <Row
            key={event}
            as="label"
            label={label}
            trailing={<Switch checked={subscription.events.includes(event)} onCheckedChange={(on) => toggle(event, on)} />}
          />
        ))}
      </Group>
    </Section>
  );
}

/** The account's other browsers with notifications on; each can be stopped from here. */
function OtherBrowsers({ subscriptions }: { subscriptions: PushSubscriptionInfo[] }) {
  const now = useNow(60_000);
  const unsubscribe = useUnsubscribe();
  const [stopping, setStopping] = useState<PushSubscriptionInfo | null>(null);
  if (subscriptions.length === 0) return null;
  return (
    <Section title="Other browsers">
      <Group>
        {subscriptions.map((sub) => (
          <ButtonRow
            key={sub.endpoint}
            label={browserOf(sub.endpoint)}
            subtitle={`Since ${day(sub.created_at, now)} · ${sub.events.length} of ${EVENTS.length} kinds`}
            chevron
            onClick={() => setStopping(sub)}
          />
        ))}
      </Group>
      {stopping && (
        <Confirm
          title={`Stop notifications to ${browserOf(stopping.endpoint)}?`}
          body="That browser gets nothing until it turns notifications on again."
          confirmLabel="Stop"
          pending={unsubscribe.isPending}
          error={unsubscribe.isError ? "Couldn't stop them. Try again." : null}
          onConfirm={() => unsubscribe.mutate(stopping.endpoint, { onSuccess: () => setStopping(null) })}
          onCancel={() => setStopping(null)}
        />
      )}
    </Section>
  );
}

/** Settings → Notifications: the push state, the button that asks for permission, and the events. */
export function Notifications() {
  const status = usePushStatus();
  const enable = useEnablePush();
  const unsubscribe = useUnsubscribe();
  const test = useTestPush();
  const push = status.data?.state;
  const current = status.data?.current;
  const info = push ? STATE[push] : null;

  return (
    <Screen title="Notifications" back="/settings">
      <div className="pt-2">
        <Section footnote={info?.note}>
          <Group>
            <Row label="Notifications" value={info?.value} />
          </Group>
        </Section>
        {push === "install" && (
          <div className="mt-4 px-5">
            <InstallHint />
          </div>
        )}
        {push === "off" && (
          <div className="mt-4 px-4">
            <Button
              variant="primary"
              size="large"
              className="w-full"
              pending={enable.isPending}
              onClick={() =>
                enable.mutate(undefined, { onError: () => toast("Couldn't turn on notifications.", "error") })
              }
            >
              Turn on notifications
            </Button>
          </div>
        )}
        {current && <EventSwitches subscription={current} />}
        {current && (
          <div className="mt-6 flex flex-col gap-2 px-4">
            <Button
              pending={test.isPending}
              onClick={() =>
                test.mutate(current.endpoint, {
                  onSuccess: () => toast("Test notification sent", "done"),
                  onError: () => toast("Couldn't send a test notification.", "error"),
                })
              }
            >
              Send a test notification
            </Button>
            <Button variant="ghost" pending={unsubscribe.isPending} onClick={() => unsubscribe.mutate(current.endpoint)}>
              Turn off on this device
            </Button>
          </div>
        )}
        {status.data && <OtherBrowsers subscriptions={status.data.others} />}
      </div>
    </Screen>
  );
}
