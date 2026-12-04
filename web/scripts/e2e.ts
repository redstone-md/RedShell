// End-to-end test of RedShell Remote against a real redshell-server, in Chromium.
//
//   npm run e2e [-- --no-build] [--shots <dir>]
//
// Builds the PWA and the server that embeds it (unless --no-build), starts the server with a
// throwaway config directory and home on a free port, and walks through the app: password
// sign-in, a shell session, an agent's approval, passkeys with Chromium's virtual authenticator,
// pairing a device, "Confirm it's you" before signing out another browser, and an SSH host with
// a port forward (e2e/steps.ts). The agent is a fake
// `claude`, so no real agent runs. Every process it starts is stopped and its folder removed,
// however it ends. With --shots, it saves screenshots of the real screens into <dir>.
// Needs cargo, curl and Chromium at /usr/bin/chromium (CHROMIUM=/path to override).

import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { parseArgs } from "node:util";
import { chromium, type Page } from "playwright-core";
import { build, Cleanup, serverBinary, StaleBuild, startServer, type TestServer } from "./e2e/server.ts";
import { STEPS, type Test } from "./e2e/steps.ts";

const { values: options } = parseArgs({
  options: {
    "no-build": { type: "boolean", default: false },
    shots: { type: "string" },
  },
});

const cleanup = new Cleanup();
// Interrupted, killed by a timeout or left by its terminal: clean up all the same.
for (const [signal, code] of [["SIGINT", 130], ["SIGTERM", 143], ["SIGHUP", 129]] as const) {
  process.on(signal, () => {
    void cleanup.run().then(() => process.exit(code));
  });
}

/** Starts the server; a server built before web/dist existed embeds none, so that gets rebuilt once. */
async function server(dir: string): Promise<TestServer> {
  const binary = await serverBinary();
  try {
    return await startServer(binary, dir, cleanup);
  } catch (error) {
    if (!(error instanceof StaleBuild) || options["no-build"]) throw error;
    await build(true);
    return startServer(binary, join(dir, "rebuilt"), cleanup);
  }
}

async function browserPage(): Promise<Page> {
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM ?? "/usr/bin/chromium",
    // The WebGL terminal draws at the device scale only when Chromium is told it at launch.
    args: ["--no-sandbox", "--force-device-scale-factor=2"],
  });
  cleanup.add(() => browser.close());
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 2,
    isMobile: true,
    hasTouch: true,
    colorScheme: "dark",
    serviceWorkers: "block",
  });
  await context.addInitScript(() => {
    // Screen-reader mode puts the terminal's rows in the DOM, where the steps read them.
    if (!localStorage.getItem("redshell:prefs")) {
      localStorage.setItem("redshell:prefs", JSON.stringify({ state: { screenReader: true }, version: 0 }));
    }
    // A step that signs in with the passkey button turns the username field's autofill off.
    if (sessionStorage.getItem("e2e:no-autofill")) PublicKeyCredential.isConditionalMediationAvailable = () => Promise.resolve(false);
  });
  const page = await context.newPage();
  page.setDefaultTimeout(20_000);
  page.on("pageerror", (error) => {
    console.error(`page error: ${error.message}`);
  });
  return page;
}

async function main(): Promise<void> {
  if (!options["no-build"]) await build(false);
  const dir = await mkdtemp(join(tmpdir(), "redshell-e2e-"));
  cleanup.add(() => rm(dir, { recursive: true, force: true }));
  const shots = options.shots;
  if (shots) await mkdir(shots, { recursive: true });

  const test: Test = {
    server: await server(dir),
    page: await browserPage(),
    shell: "",
    shoot: async (name) => {
      if (!shots) return;
      await test.page.evaluate(() => document.fonts.ready);
      await test.page.waitForTimeout(600);
      await test.page.screenshot({ path: join(shots, `${name}.png`) });
    },
  };
  for (const [index, step] of STEPS.entries()) {
    const started = Date.now();
    try {
      await step.run(test);
    } catch (error) {
      const shown = await test.page.evaluate(() => document.body.innerText).catch(() => "");
      throw new Error(`step ${index + 1} failed: ${step.name}\nThe page was at ${test.page.url()}, showing:\n${shown}`, { cause: error });
    }
    console.log(`ok ${index + 1} ${step.name} (${((Date.now() - started) / 1000).toFixed(1)}s)`);
  }
}

try {
  await main();
  console.log(`\nAll ${STEPS.length} steps passed.`);
} catch (error) {
  console.error("\nFAILED:", error);
  process.exitCode = 1;
} finally {
  await cleanup.run();
}
