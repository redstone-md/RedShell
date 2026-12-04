// What the e2e test (../e2e.ts) does in the browser, step by step, against the real server.
// Steps run in order and build on each other: one page, one signed-in browser.

import { readFile } from "node:fs/promises";
import { join } from "node:path";
import type { Locator, Page } from "playwright-core";
import type { BrowserSession, PairStarted, PairStatus, Passkey, SessionInfo, User } from "../../src/protocol/index.ts";
import { type TestServer, USER } from "./server.ts";

export interface Test {
  page: Page;
  server: TestServer;
  /** Saves a screenshot of the page as `<name>.png` when the run collects them. */
  shoot: (name: string) => Promise<void>;
  /** The shell session the steps start, rename and end. */
  shell: string;
}

export interface Step {
  name: string;
  run: (test: Test) => Promise<void>;
}

const visible = (locator: Locator) => locator.first().waitFor({ state: "visible" });

/** The dialog that asks for the password or a passkey before a change that needs it. */
const confirmIdentity = (page: Page) => page.getByRole("dialog", { name: "Confirm it's you" });

/** The terminal's rows as xterm's screen-reader mode puts them in the DOM. */
const terminal = (page: Page) => page.locator(".xterm-accessibility-tree");

/** Opens the session menu in the header and picks `item`. */
async function sessionMenu(page: Page, item: string): Promise<void> {
  await page.getByRole("button", { name: "More" }).click();
  await page.getByRole("menuitem", { name: item }).click();
}

async function startFromSheet(page: Page, kind: "Agent" | "Shell", profile: RegExp): Promise<string> {
  await page.getByRole("button", { name: "New session" }).first().click();
  await page.getByRole("radio", { name: kind, exact: true }).click();
  await page.getByRole("radio", { name: profile }).click();
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await page.waitForURL(/\/s\//);
  return decodeURIComponent(new URL(page.url()).pathname.slice("/s/".length));
}

async function signOut({ page, server }: Test): Promise<void> {
  await page.goto(`${server.url}/settings`);
  await page.getByRole("button", { name: "Sign out" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Sign out" }).click();
  await page.waitForURL(/\/signin/);
}

/** Back where it signed out from, and with the passkey: its last use moved. */
async function signedInWithPasskey({ page, server }: Test, before: number | null): Promise<void> {
  await page.waitForURL(`${server.url}/settings`);
  await visible(page.getByRole("heading", { name: "Settings" }));
  const [passkey] = await server.device.get<Passkey[]>("/api/account/passkeys");
  if (!passkey?.last_used_at || passkey.last_used_at === before) throw new Error("the passkey was not used to sign in");
}

const lastUsed = async ({ server }: Test) => (await server.device.get<Passkey[]>("/api/account/passkeys"))[0]?.last_used_at ?? null;

export const STEPS: Step[] = [
  {
    name: "a session started elsewhere is in the inbox after a password sign-in",
    run: async ({ page, server }) => {
      await server.device.post<SessionInfo>("/api/sessions", { profile: "shell", cwd: server.project, name: "dev server" });
      await page.goto(`${server.url}/`);
      await page.waitForURL(/\/signin/);
      await page.getByLabel("Username").fill(USER.username);
      await page.getByLabel("Password", { exact: true }).fill(USER.password);
      await page.getByRole("button", { name: "Sign in", exact: true }).click();
      await page.waitForURL(`${server.url}/`);
      await visible(page.getByText("dev server", { exact: true }));
    },
  },
  {
    name: "a new shell session runs what the composer sends",
    run: async (test) => {
      const { page } = test;
      test.shell = await startFromSheet(page, "Shell", /^sh/);
      const composer = page.getByRole("textbox").last();
      await composer.fill("echo e2e-$((6*7))");
      await composer.press("Enter");
      await visible(terminal(page).getByText("e2e-42"));
      await test.shoot("session-dark");
    },
  },
  {
    name: "the session is renamed on the server",
    run: async ({ page, server, shell }) => {
      await sessionMenu(page, "Rename");
      await page.getByRole("textbox", { name: "Name" }).fill("build shell");
      await page.getByRole("button", { name: "Save" }).click();
      await visible(page.getByRole("heading", { name: "build shell" }));
      const sessions = await server.device.get<SessionInfo[]>("/api/sessions");
      if (sessions.find((s) => s.id === shell)?.name !== "build shell") throw new Error("the server kept the old name");
    },
  },
  {
    name: "an agent's permission request is allowed from the sheet",
    run: async ({ page, shoot }) => {
      await page.getByRole("button", { name: "Back to sessions" }).click();
      await startFromSheet(page, "Agent", /Claude Code/);
      await visible(terminal(page).getByText("fake-claude: started"));
      await visible(page.getByText("npm test"));
      await shoot("approval-dark");
      await page.getByRole("button", { name: "Allow", exact: true }).click();
      await visible(terminal(page).getByText("fake-claude decision: allow"));
    },
  },
  {
    name: "the inbox shows the agent waiting again and the renamed shell",
    run: async ({ page, server, shoot }) => {
      // The fake asks a second time, and that sheet stays up over the session.
      await visible(page.getByText("src/feed.ts"));
      await page.goto(`${server.url}/`);
      await visible(page.getByText("build shell"));
      await visible(page.getByText("Needs you"));
      await shoot("inbox-dark");
    },
  },
  {
    name: "ending the shell kills it on the server",
    run: async ({ page, server, shell }) => {
      await page.goto(`${server.url}/s/${encodeURIComponent(shell)}`);
      await sessionMenu(page, "End session");
      await page.getByRole("dialog").getByRole("button", { name: "End session" }).click();
      await page.waitForURL(`${server.url}/`);
      const sessions = await server.device.get<SessionInfo[]>("/api/sessions");
      if (sessions.some((s) => s.id === shell)) throw new Error("the session is still running");
    },
  },
  {
    name: "a passkey is added in settings",
    run: async ({ page, server, shoot }) => {
      const cdp = await page.context().newCDPSession(page);
      await cdp.send("WebAuthn.enable");
      await cdp.send("WebAuthn.addVirtualAuthenticator", {
        options: {
          protocol: "ctap2",
          transport: "internal",
          hasResidentKey: true,
          hasUserVerification: true,
          isUserVerified: true,
          automaticPresenceSimulation: true,
        },
      });
      // Signing in with the password counts as a re-authentication: no "Confirm it's you".
      await page.goto(`${server.url}/settings/passkeys`);
      await page.getByRole("button", { name: "Add a passkey" }).click();
      await visible(page.getByText(/^Added /));
      if (await confirmIdentity(page).isVisible()) throw new Error("adding a passkey right after signing in asked to confirm it's the user");
      const passkeys = await server.device.get<Passkey[]>("/api/account/passkeys");
      if (passkeys.length !== 1) throw new Error(`expected one passkey, the server has ${passkeys.length}`);
      await shoot("passkeys-dark");
    },
  },
  {
    name: "the passkey signs in from the button",
    run: async (test) => {
      const before = await lastUsed(test);
      // Without autofill the sign-in screen waits for the button.
      await test.page.evaluate(() => sessionStorage.setItem("e2e:no-autofill", "1"));
      await signOut(test);
      await test.page.getByRole("button", { name: "Sign in with passkey" }).click();
      await signedInWithPasskey(test, before);
      await test.page.evaluate(() => sessionStorage.removeItem("e2e:no-autofill"));
    },
  },
  {
    name: "the passkey signs in from the username field's autofill",
    run: async (test) => {
      const before = await lastUsed(test);
      // The virtual authenticator answers the conditional request at once, like a tap on the suggestion.
      await signOut(test);
      await signedInWithPasskey(test, before);
    },
  },
  {
    name: "a device is paired by typing its code, confirmed with a passkey, and collects its token",
    run: async ({ page, server, shoot }) => {
      const started = await server.as().post<PairStarted>("/api/pair", { device_name: "Workstation", platform: "Linux" });
      await page.goto(`${server.url}/pair`);
      await page.getByLabel("Pairing code").fill(started.code);
      await visible(page.getByText("Workstation"));
      await visible(page.getByText(/^Approving signs this device in as andy/));
      await visible(page.getByText(/from 127\.0\.0\.1$/));
      // The browser and curl share an address, so the request isn't from another network.
      if (await page.getByText(/different network/).isVisible()) throw new Error("a pairing from this address is flagged as from elsewhere");
      await shoot("pair-dark");
      // Approving needs a recent re-authentication: the passkey gives it, and the approval goes on.
      server.expireReauth();
      await page.getByRole("button", { name: "Approve" }).click();
      await confirmIdentity(page).getByRole("button", { name: "Use a passkey" }).click();
      await visible(page.getByText("Workstation is paired"));

      const status = await server.as(started.poll_secret).get<PairStatus>(`/api/pair/${started.id}`);
      if (status.state !== "approved") throw new Error(`the pairing is ${status.state}`);
      const me = await server.as(status.device_token).get<User>("/api/auth/me");
      if (me.username !== USER.username) throw new Error("the device token is not the user's");
    },
  },
  {
    name: "signing out another browser asks to confirm it's you once the last time has lapsed",
    run: async ({ page, server, shoot }) => {
      await server.as().post("/api/auth/sign-in", USER);
      const browsers = await server.device.get<BrowserSession[]>("/api/account/sessions");
      const other = browsers.reduce((newest, b) => (b.created_at > newest.created_at ? b : newest));
      server.expireReauth();

      await page.goto(`${server.url}/settings/devices/browser/${other.id}`);
      await page.getByRole("button", { name: "Revoke" }).click();
      await page.getByRole("dialog").getByRole("button", { name: "Revoke" }).click();
      const dialog = confirmIdentity(page);
      await dialog.getByLabel("Password", { exact: true }).fill(USER.password);
      await shoot("confirm-identity-dark");
      await dialog.getByRole("button", { name: "Continue" }).click();
      await page.waitForURL(`${server.url}/settings/devices`);
      const left = await server.device.get<BrowserSession[]>("/api/account/sessions");
      if (left.some((b) => b.id === other.id)) throw new Error("the other browser is still signed in");
    },
  },
  {
    name: "an SSH host with a port forward is saved to the server's config",
    run: async ({ page, server, shoot }) => {
      await page.goto(`${server.url}/hosts/new`);
      await page.getByLabel("Name", { exact: true }).fill("lab");
      await page.getByLabel("Host", { exact: true }).fill("10.0.4.20");
      await page.getByLabel("User", { exact: true }).fill("andy");
      await page.getByText("Forward SSH agent").click();
      await page.getByRole("button", { name: "Add port forward" }).click();
      const dialog = page.getByRole("dialog");
      await dialog.getByLabel("Local port").fill("5432");
      await dialog.getByLabel("Destination").fill("db.internal");
      await dialog.getByLabel("Port", { exact: true }).fill("5432");
      await dialog.getByLabel("Label").fill("Postgres");
      await dialog.getByRole("button", { name: "Done" }).click();
      await page.getByRole("button", { name: "Save" }).click();
      await page.waitForURL(`${server.url}/hosts`);
      await page.getByText("lab", { exact: true }).click();
      await page.getByText("Host saved").waitFor({ state: "hidden" });
      await page.getByRole("heading", { name: "On connect" }).evaluate((heading) => {
        heading.scrollIntoView({ block: "start" });
      });
      await visible(page.getByText("Postgres"));
      await shoot("host-dark");

      const config = await readFile(join(server.config, "config.toml"), "utf8");
      for (const line of ['name = "lab"', "forward_agent = true", 'target_host = "db.internal"']) {
        if (!config.includes(line)) throw new Error(`config.toml lacks ${line}:\n${config}`);
      }
    },
  },
  {
    name: "notifications are offered in settings",
    run: async ({ page, server }) => {
      await page.goto(`${server.url}/settings/notifications`);
      await visible(page.getByRole("button", { name: "Turn on notifications" }));
    },
  },
];
