import { Share } from "lucide-react";
import type { NotificationEvents } from "../../api/types";
import { Button } from "../../components/Button";
import { Group, Row, Section } from "../../components/List";
import { Screen } from "../../components/Screen";
import { Switch } from "../../components/Switch";
import { type PushState, useDisablePush, useEnablePush, useNotifyEvents, usePushState, useTestPush } from "../../pwa/push";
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

const EVENTS: { key: keyof NotificationEvents; label: string }[] = [
  { key: "approvals", label: "Approvals" },
  { key: "input", label: "Waiting for input" },
  { key: "finished", label: "Finished" },
  { key: "failed", label: "Failed" },
];

/** The install hint for iPhone Safari: Share → Add to Home Screen. */
export function InstallHint() {
  return (
    <p className="flex items-center gap-2 text-body">
      <Share size={20} className="shrink-0 text-muted-foreground" aria-hidden />
      Share → Add to Home Screen
    </p>
  );
}

/** Settings → Notifications: the push state, the button that asks for permission, and the events. */
export function Notifications() {
  const state = usePushState();
  const enable = useEnablePush();
  const disable = useDisablePush();
  const test = useTestPush();
  const { events, set } = useNotifyEvents();
  const push = state.data;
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
        <Section title="Notify me about">
          <Group>
            {EVENTS.map(({ key, label }) => (
              <Row key={key} as="label" label={label} trailing={<Switch checked={events[key]} onCheckedChange={(on) => set(key, on)} />} />
            ))}
          </Group>
        </Section>
        {push === "on" && (
          <div className="mt-6 flex flex-col gap-2 px-4">
            <Button
              pending={test.isPending}
              onClick={() =>
                test.mutate(undefined, {
                  onSuccess: () => toast("Test notification sent", "done"),
                  onError: () => toast("Couldn't send a test notification.", "error"),
                })
              }
            >
              Send a test notification
            </Button>
            <Button variant="ghost" pending={disable.isPending} onClick={() => disable.mutate()}>
              Turn off on this device
            </Button>
          </div>
        )}
      </div>
    </Screen>
  );
}
