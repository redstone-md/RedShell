// Screenshots of every screen and key state against the mock backend, for design review.
//
//   npm run build && npx vite preview --port 4173 &
//   npm run screenshots -- [--out dir] [--scale 3] [--only name,name] [--url http://localhost:4173]
//
// Uses the system Chromium (CHROMIUM=/path to override) through playwright-core.

import { mkdir } from "node:fs/promises";
import { parseArgs } from "node:util";
import { chromium, type Page } from "playwright-core";

const { values } = parseArgs({
  options: {
    out: { type: "string", default: "shots" },
    scale: { type: "string", default: "2" },
    only: { type: "string" },
    url: { type: "string", default: "http://localhost:4173" },
  },
});

type Scheme = "dark" | "light";

interface Shot {
  name: string;
  path: string;
  scheme?: Scheme;
  wide?: boolean;
  offline?: boolean;
  wait?: number;
  act?: (page: Page) => Promise<void>;
}

const PHONE = { width: 390, height: 844 };
const DESKTOP = { width: 1280, height: 800 };

const both = (shot: Shot): Shot[] => [
  { ...shot, name: `${shot.name}-dark`, scheme: "dark" },
  { ...shot, name: `${shot.name}-light`, scheme: "light" },
];

const shots: Shot[] = [
  ...both({ name: "signin", path: "/signin?mock=signed-out" }),
  {
    name: "signin-rate-limited-dark",
    path: "/signin?mock=rate-limited",
    act: async (page) => {
      await page.getByLabel("Username").fill("andy");
      await page.getByLabel("Password", { exact: true }).fill("not the password");
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await page.getByText("Too many attempts").waitFor();
    },
  },
  { name: "signin-unreachable-dark", path: "/signin?mock=unreachable", wait: 1200 },
  { name: "signin-passkeys-off-dark", path: "/signin?mock=passkeys-off" },
  {
    name: "passkeys-off-dark",
    path: "/signin?mock=passkeys-off",
    act: async (page) => {
      await page.getByLabel("Username").fill("andy");
      await page.getByLabel("Password", { exact: true }).fill("a long password");
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      // The mock keeps its state for the page load only: move inside the app.
      await page.getByRole("link", { name: "Settings" }).click();
      await page.getByRole("link", { name: /Passkeys/ }).click();
      await page.waitForTimeout(600);
    },
  },
  {
    name: "signin-passkey-required-dark",
    path: "/settings?mock=passkey-only",
    act: async (page) => {
      await page.getByRole("button", { name: "Sign out" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Sign out" }).click();
      await page.getByLabel("Username").fill("andy");
      await page.getByLabel("Password", { exact: true }).fill("a long password");
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await page.getByText("signs in with a passkey").waitFor();
    },
  },
  ...both({ name: "setup", path: "/setup?mock=setup&code=demo" }),
  { name: "setup-expired-dark", path: "/setup?mock=setup-expired&code=old" },
  {
    name: "pair-dark",
    path: "/pair?mock",
    act: async (page) => {
      await page.getByLabel("Pairing code").fill("kx74mp");
      await page.getByRole("button", { name: "Approve" }).waitFor();
      await page.waitForTimeout(400);
    },
  },
  ...both({ name: "inbox", path: "/?mock" }),
  { name: "inbox-empty-dark", path: "/?mock=empty" },
  { name: "inbox-loading-dark", path: "/?mock=loading", wait: 800 },
  { name: "inbox-error-dark", path: "/?mock=error", wait: 1500 },
  { name: "inbox-reconnecting-dark", path: "/?mock=reconnecting", wait: 3500 },
  { name: "inbox-offline-light", path: "/?mock", scheme: "light", offline: true },
  { name: "inbox-banner-dark", path: "/?mock=arrival", wait: 3400 },
  ...both({ name: "approval-command", path: "/s/aurora?mock", wait: 1600 }),
  ...both({ name: "approval-diff", path: "/s/aurora?mock=diff", wait: 1600 }),
  { name: "approval-other-dark", path: "/s/aurora?mock=other", wait: 1600 },
  { name: "approval-expiring-dark", path: "/s/aurora?mock=expiring", wait: 1600 },
  { name: "approval-remote-dark", path: "/s/aurora?mock=remote-answer", wait: 4600 },
  {
    name: "approval-send-failed-dark",
    path: "/s/aurora?mock=answer-fails",
    wait: 1600,
    act: async (page) => {
      await page.getByRole("button", { name: "Allow", exact: true }).click();
      await page.getByRole("alert").waitFor();
    },
  },
  {
    name: "session-peek-dark",
    path: "/s/aurora?mock",
    wait: 1600,
    act: async (page) => {
      await page.keyboard.press("Escape");
      await page.waitForTimeout(500);
    },
  },
  ...both({ name: "session-input", path: "/s/api-gateway?mock", wait: 1200 }),
  { name: "session-working-dark", path: "/s/aurora-web?mock", wait: 3000 },
  { name: "session-shell-light", path: "/s/shell-aurora?mock", scheme: "light", wait: 1200 },
  { name: "session-failed-dark", path: "/s/prod-api?mock", wait: 1200 },
  { name: "session-reconnecting-dark", path: "/s/docs?mock=reconnecting", wait: 3500 },
  { name: "session-gone-dark", path: "/s/nope?mock", wait: 800 },
  ...both({
    name: "new-session",
    path: "/?mock",
    act: async (page) => {
      await page.getByRole("button", { name: "New session" }).first().click();
      await page.waitForTimeout(700);
    },
  }),
  {
    name: "new-session-error-dark",
    path: "/?mock",
    act: async (page) => {
      await page.getByRole("button", { name: "New session" }).first().click();
      await page.getByRole("radio", { name: /OpenCode/ }).click();
      await page.getByRole("button", { name: "Start", exact: true }).click();
      await page.getByRole("alert").waitFor();
    },
  },
  ...both({ name: "settings", path: "/settings?mock" }),
  { name: "settings-passkey-only-dark", path: "/settings?mock=passkey-only" },
  { name: "passkeys-dark", path: "/settings/passkeys?mock" },
  { name: "devices-dark", path: "/settings/devices?mock" },
  { name: "notifications-dark", path: "/settings/notifications?mock" },
  { name: "notifications-on-dark", path: "/settings/notifications?mock=push-on" },
  { name: "password-light", path: "/settings/password?mock", scheme: "light" },
  ...both({ name: "hosts", path: "/hosts?mock" }),
  { name: "host-detail-dark", path: "/hosts/prod-api?mock" },
  {
    name: "host-forwards-dark",
    path: "/hosts/prod-api?mock",
    act: async (page) => {
      await page.getByRole("heading", { name: "Port forwards" }).scrollIntoViewIfNeeded();
      await page.waitForTimeout(300);
    },
  },
  {
    name: "host-forward-dialog-dark",
    path: "/hosts/prod-api?mock",
    act: async (page) => {
      await page.getByRole("button", { name: /Postgres/ }).click();
      await page.waitForTimeout(500);
    },
  },
  { name: "wide-session-dark", path: "/s/aurora?mock", wide: true, wait: 1600 },
  { name: "wide-session-light", path: "/s/aurora-web?mock", wide: true, scheme: "light", wait: 1600 },
  { name: "wide-settings-dark", path: "/settings?mock", wide: true },
  { name: "wide-signin-dark", path: "/signin?mock=signed-out", wide: true },
];

const only = values.only?.split(",");
const selected = only ? shots.filter((shot) => only.some((name) => shot.name.startsWith(name))) : shots;
await mkdir(values.out, { recursive: true });

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM ?? "/usr/bin/chromium",
  args: ["--no-sandbox"],
});

for (const shot of selected) {
  const context = await browser.newContext({
    viewport: shot.wide ? DESKTOP : PHONE,
    deviceScaleFactor: Number(values.scale),
    colorScheme: shot.scheme ?? "dark",
    hasTouch: !shot.wide,
    isMobile: !shot.wide,
    serviceWorkers: "block",
  });
  const page = await context.newPage();
  page.on("pageerror", (error) => console.error(`${shot.name}: ${error.message}`));
  await page.goto(`${values.url}${shot.path}`);
  if (shot.offline) {
    await page.waitForTimeout(1200);
    await context.setOffline(true);
    await page.evaluate(() => window.dispatchEvent(new Event("offline")));
  }
  await page.evaluate(() => document.fonts.ready);
  await page.waitForTimeout(shot.wait ?? 900);
  await shot.act?.(page);
  await page.screenshot({ path: `${values.out}/${shot.name}.png` });
  console.log(shot.name);
  await context.close();
}

await browser.close();
