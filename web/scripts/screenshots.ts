// Screenshots of every screen and key state against the mock backend, for design review.
//
//   npm run screenshots -- [--out dir] [--scale 3] [--only name,name] [--no-build] [--url http://localhost:5173]
//
// Builds the mock build (`vite build --mode mock` into dist-mock/; --no-build reuses it), serves
// it with `vite preview` on a free port for the run, and stops it at the end. --url shoots a server
// that is already running instead, such as the dev server. Production builds carry no mock.
// Uses the system Chromium (CHROMIUM=/path to override) through playwright-core.

import { mkdir } from "node:fs/promises";
import { parseArgs } from "node:util";
import { chromium, type Page } from "playwright-core";
import { build, preview, type PreviewServer } from "vite";

const { values } = parseArgs({
  options: {
    out: { type: "string", default: "shots" },
    scale: { type: "string", default: "2" },
    only: { type: "string" },
    url: { type: "string" },
    "no-build": { type: "boolean", default: false },
  },
});

type Scheme = "dark" | "light";

interface Shot {
  name: string;
  path: string;
  scheme?: Scheme;
  wide?: boolean;
  /** A phone on its side, 844×390. */
  landscape?: boolean;
  offline?: boolean;
  wait?: number;
  act?: (page: Page) => Promise<void>;
}

const PHONE = { width: 390, height: 844 };
const LANDSCAPE = { width: 844, height: 390 };
const DESKTOP = { width: 1280, height: 800 };

/** Opens the new-session sheet and its "Other folder…" path field, typing `path`. */
async function otherFolder(page: Page, path: string): Promise<void> {
  await page.getByRole("button", { name: "New session" }).first().click();
  await page.getByRole("button", { name: "Other folder…" }).click();
  await page.getByRole("textbox", { name: "Folder" }).fill(path);
  await page.waitForTimeout(500);
}

/** Through setup's account step to the passkey step. */
async function setupAccount(page: Page): Promise<void> {
  await page.getByLabel("Username").fill("andy");
  await page.getByLabel("Password", { exact: true }).fill("a long password");
  await page.getByLabel("Confirm password").fill("a long password");
  await page.getByRole("button", { name: "Continue" }).click();
  await page.getByRole("heading", { name: "Add a passkey" }).waitFor();
  await page.waitForTimeout(400);
}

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
  { name: "setup-passkey-dark", path: "/setup?mock=setup&code=demo", act: setupAccount },
  {
    name: "setup-notifications-dark",
    path: "/setup?mock=setup&code=demo",
    act: async (page) => {
      await setupAccount(page);
      await page.getByRole("button", { name: "Skip for now" }).click();
      await page.waitForTimeout(400);
    },
  },
  {
    name: "setup-done-dark",
    path: "/setup?mock=setup&code=demo",
    act: async (page) => {
      await setupAccount(page);
      await page.getByRole("button", { name: "Skip for now" }).click();
      await page.getByRole("button", { name: "Not now" }).click();
      await page.waitForTimeout(400);
    },
  },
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
  {
    name: "inbox-menu-dark",
    path: "/?mock",
    act: async (page) => {
      await page.getByRole("link", { name: /^docs,/ }).click({ button: "right" });
      await page.waitForTimeout(400);
    },
  },
  // Banners come only from other screens than the inbox.
  { name: "banner-dark", path: "/settings?mock=arrival", wait: 3400 },
  ...both({ name: "approval-command", path: "/s/aurora?mock", wait: 1600 }),
  ...both({ name: "approval-diff", path: "/s/aurora?mock=diff", wait: 1600 }),
  { name: "approval-other-dark", path: "/s/aurora?mock=other", wait: 1600 },
  { name: "approval-command-landscape-dark", path: "/s/aurora?mock", landscape: true, wait: 1600 },
  { name: "approval-diff-landscape-dark", path: "/s/aurora?mock=diff", landscape: true, wait: 1600 },
  { name: "approval-other-landscape-light", path: "/s/aurora?mock=other", landscape: true, scheme: "light", wait: 1600 },
  { name: "approval-write-dark", path: "/s/aurora?mock=write", wait: 1600 },
  { name: "approval-write-landscape-dark", path: "/s/aurora?mock=write", landscape: true, wait: 1600 },
  {
    name: "approval-write-landscape-all-dark",
    path: "/s/aurora?mock=write",
    landscape: true,
    wait: 1600,
    act: async (page) => {
      await page.getByRole("button", { name: "Show all", exact: true }).click();
      await page.waitForTimeout(400);
    },
  },
  {
    name: "approval-send-failed-landscape-dark",
    path: "/s/aurora?mock=answer-fails",
    landscape: true,
    wait: 1600,
    act: async (page) => {
      await page.getByRole("button", { name: "Allow", exact: true }).click();
      await page.getByRole("alert").waitFor();
    },
  },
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
  {
    name: "session-menu-dark",
    path: "/s/docs?mock",
    wait: 1200,
    act: async (page) => {
      await page.getByRole("button", { name: "More" }).click();
      await page.waitForTimeout(400);
    },
  },
  {
    name: "session-toast-dark",
    path: "/s/docs?mock",
    wait: 1200,
    act: async (page) => {
      await page.getByRole("button", { name: "More" }).click();
      await page.getByRole("menuitem", { name: "Copy path" }).click();
      await page.waitForTimeout(500);
    },
  },
  {
    name: "session-composer-light",
    path: "/s/shell-aurora?mock",
    scheme: "light",
    wait: 1200,
    act: async (page) => {
      const composer = page.getByRole("textbox").last();
      await composer.fill("for f in src/*.ts\ndo wc -l \"$f\"\ndone");
      await page.waitForTimeout(300);
    },
  },
  ...both({
    name: "new-session",
    path: "/?mock",
    act: async (page) => {
      await page.getByRole("button", { name: "New session" }).first().click();
      await page.waitForTimeout(700);
    },
  }),
  { name: "new-session-folder-dark", path: "/?mock", act: (page) => otherFolder(page, "~/src/a") },
  {
    name: "new-session-error-dark",
    path: "/?mock",
    act: async (page) => {
      await otherFolder(page, "~/src/nope");
      await page.getByRole("button", { name: "Start", exact: true }).click();
      await page.getByRole("alert").waitFor();
    },
  },
  ...both({ name: "settings", path: "/settings?mock" }),
  { name: "settings-passkey-only-dark", path: "/settings?mock=passkey-only" },
  { name: "passkeys-dark", path: "/settings/passkeys?mock" },
  { name: "devices-dark", path: "/settings/devices?mock" },
  {
    name: "confirm-identity-dark",
    path: "/settings/devices/device/1?mock",
    act: async (page) => {
      await page.getByRole("button", { name: "Revoke" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Revoke" }).click();
      await page.getByRole("dialog", { name: "Confirm it's you" }).waitFor();
      await page.waitForTimeout(400);
    },
  },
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
  ...both({
    name: "host-forward",
    path: "/hosts/prod-api?mock",
    act: async (page) => {
      await page.getByRole("button", { name: /Postgres/ }).click();
      await page.waitForTimeout(700);
    },
  }),
  ...both({ name: "host-new", path: "/hosts/new?mock" }),
  { name: "host-imported-dark", path: "/hosts/gpu-box?mock" },
  { name: "wide-session-dark", path: "/s/aurora?mock", wide: true, wait: 1600 },
  { name: "wide-session-light", path: "/s/aurora-web?mock", wide: true, scheme: "light", wait: 1600 },
  { name: "wide-empty-dark", path: "/?mock", wide: true },
  { name: "wide-settings-dark", path: "/settings?mock", wide: true },
  {
    name: "wide-send-failed-dark",
    path: "/s/aurora?mock=answer-fails",
    wide: true,
    wait: 1600,
    act: async (page) => {
      await page.getByRole("button", { name: "Allow", exact: true }).click();
      await page.getByRole("alert").waitFor();
    },
  },
  { name: "wide-signin-dark", path: "/signin?mock=signed-out", wide: true },
];

const only = values.only?.split(",");
const selected = only ? shots.filter((shot) => only.some((name) => shot.name.startsWith(name))) : shots;
await mkdir(values.out, { recursive: true });

const OUT_DIR = "dist-mock";
let server: PreviewServer | null = null;
let base = values.url;
if (!base) {
  if (!values["no-build"]) await build({ mode: "mock", logLevel: "warn", build: { outDir: OUT_DIR } });
  server = await preview({ mode: "mock", build: { outDir: OUT_DIR }, preview: { port: 0, host: "127.0.0.1" }, logLevel: "warn" });
  base = server.resolvedUrls?.local[0]?.replace(/\/$/, "");
  if (!base) throw new Error("vite preview has no local URL");
}

const browser = await chromium.launch({
  executablePath: process.env.CHROMIUM ?? "/usr/bin/chromium",
  // The WebGL terminal draws at the device scale only when Chromium is told it at launch.
  args: ["--no-sandbox", `--force-device-scale-factor=${values.scale}`],
});

for (const shot of selected) {
  const context = await browser.newContext({
    viewport: shot.wide ? DESKTOP : shot.landscape ? LANDSCAPE : PHONE,
    deviceScaleFactor: Number(values.scale),
    colorScheme: shot.scheme ?? "dark",
    hasTouch: !shot.wide,
    isMobile: !shot.wide,
    serviceWorkers: "block",
  });
  const page = await context.newPage();
  page.on("pageerror", (error) => console.error(`${shot.name}: ${error.message}`));
  await page.goto(`${base}${shot.path}`);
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
await server?.close();
