// The server side of the e2e test (../e2e.ts): builds, a redshell-server with a throwaway config
// directory and home, and an API client that talks to it with curl, as a desktop would.

import { execFile, spawn } from "node:child_process";
import { chmod, mkdir, open, readdir, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { createHttp, type Http } from "../../src/api/http.ts";
import type { SignInResponse } from "../../src/protocol/index.ts";

export const WEB = fileURLToPath(new URL("../..", import.meta.url));
const ROOT = resolve(WEB, "..");
export const USER = { username: "andy", password: "e2e-correct-horse-battery" };

const exec = promisify(execFile);
const sleep = (ms: number) => new Promise((done) => setTimeout(done, ms));

/** Things to undo when the test ends, however it ends; the last added goes first. */
export class Cleanup {
  private readonly undo: (() => Promise<unknown>)[] = [];

  add(undo: () => Promise<unknown>): void {
    this.undo.push(undo);
  }

  async run(): Promise<void> {
    for (const undo of this.undo.splice(0).reverse()) {
      await undo().catch((error: unknown) => {
        console.error("cleanup:", error);
      });
    }
  }
}

/** Runs a build step with its output on this terminal. */
async function run(command: string, args: string[], cwd: string): Promise<void> {
  const child = spawn(command, args, { cwd, stdio: "inherit" });
  const code = await new Promise<number | null>((done) => child.on("exit", done));
  if (code !== 0) throw new Error(`${command} ${args.join(" ")} exited with ${String(code)}`);
}

/** The PWA, then the server that embeds it; `clean` first makes cargo embed a new web/dist. */
export async function build(clean: boolean): Promise<void> {
  await run("npm", ["run", "build"], WEB);
  if (clean) await run("cargo", ["clean", "-p", "redshell-server"], ROOT);
  await run("cargo", ["build", "-p", "redshell-server"], ROOT);
}

/** Sends a request with curl: no browser, no Origin, like the desktop or a script. */
async function curl(url: string, init: RequestInit): Promise<Response> {
  const args = ["-s", "-X", init.method ?? "GET", "-w", "\n%{http_code}"];
  new Headers(init.headers).forEach((value, name) => args.push("-H", `${name}: ${value}`));
  if (typeof init.body === "string") args.push("--data-raw", init.body);
  const { stdout } = await exec("curl", [...args, url]);
  const cut = stdout.lastIndexOf("\n");
  return new Response(stdout.slice(0, cut) || null, { status: Number(stdout.slice(cut + 1)) });
}

/** The fake Claude Code: asks for two permissions through the hook URL in its `--settings` file. */
const FAKE_CLAUDE = `#!${process.execPath}
const fs = require("node:fs");
const args = process.argv.slice(2);
const settings = JSON.parse(fs.readFileSync(args[args.indexOf("--settings") + 1], "utf8"));
const url = settings.hooks.PermissionRequest[0].hooks[0].url;
async function ask(tool_name, tool_input) {
  const response = await fetch(url, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ hook_event_name: "PermissionRequest", tool_name, tool_input, permission_suggestions: [] }),
  });
  const text = await response.text();
  return text ? JSON.parse(text).hookSpecificOutput.decision.behavior : "none";
}
(async () => {
  console.log("fake-claude: started");
  console.log("fake-claude decision: " + (await ask("Bash", { command: "npm test", description: "Run the test suite" })));
  await ask("Edit", { file_path: "src/feed.ts", old_string: "const limit = 10;", new_string: "const limit = 50;" });
})();
setInterval(() => {}, 1 << 30);
`;

const NO_CODEX = "#!/bin/sh\necho 'codex does not run in the e2e test'\nexit 1\n";

async function freePort(): Promise<number> {
  const server = createServer();
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  await new Promise((done) => server.close(done));
  if (address === null || typeof address === "string") throw new Error("no free port");
  return address.port;
}

/** Processes whose environment carries `marker`: the server and every session it started. */
async function processesMarked(marker: string): Promise<number[]> {
  const found: number[] = [];
  for (const entry of await readdir("/proc").catch(() => [])) {
    if (!/^\d+$/.test(entry) || Number(entry) === process.pid) continue;
    const environ = await readFile(`/proc/${entry}/environ`, "utf8").catch(() => "");
    if (environ.split("\0").includes(marker)) found.push(Number(entry));
  }
  return found;
}

export interface TestServer {
  /** What the browser opens: `http://localhost:<port>`, the server's `public_url`. */
  url: string;
  config: string;
  /** A folder sessions start in. */
  project: string;
  /** The API as a client that is not a browser, signed in with `token` when given. */
  as: (token?: string) => Http;
  /** The API as a desktop signed in as the test user. */
  device: Http;
  /** Lets every browser's last re-authentication lapse, as five minutes would. */
  expireReauth: () => void;
}

/** The server embeds an older PWA than web/dist (see crates/redshell-server/build.rs). */
export class StaleBuild extends Error {
  constructor() {
    super("The server embeds another web/dist than the one built: run the test without --no-build.");
  }
}

/**
 * Starts the server in `dir`, with `[terminal] shell = "/bin/sh"`, its own home (so neither the
 * user's ~/.ssh/config nor their agents' settings are read), the fake `claude` and a refusing
 * `codex` first on its PATH, and the test user.
 */
export async function startServer(binary: string, dir: string, cleanup: Cleanup): Promise<TestServer> {
  const port = await freePort();
  const url = `http://localhost:${port}`;
  const config = join(dir, "config");
  const home = join(dir, "home");
  const bin = join(dir, "bin");
  const project = join(home, "src", "aurora");
  for (const folder of [config, bin, project]) await mkdir(folder, { recursive: true });
  await writeFile(join(config, "config.toml"), `[server]\nlisten = "127.0.0.1:${port}"\npublic_url = "${url}"\n\n[terminal]\nshell = "/bin/sh"\n`);
  await writeFile(join(bin, "claude"), FAKE_CLAUDE);
  await writeFile(join(bin, "codex"), NO_CODEX);
  for (const agent of ["claude", "codex"]) await chmod(join(bin, agent), 0o755);

  const env = { PATH: `${bin}:/usr/bin:/bin`, HOME: home, XDG_CONFIG_HOME: join(home, ".config"), LANG: "C.UTF-8", REDSHELL_E2E: dir };
  const add = spawn(binary, ["--config", config, "user", "add", USER.username, "--password-stdin"], { env, stdio: ["pipe", "ignore", "inherit"] });
  add.stdin.end(`${USER.password}\n`);
  if ((await new Promise((done) => add.on("exit", done))) !== 0) throw new Error("user add failed");

  const logFile = join(dir, "server.log");
  const log = await open(logFile, "w");
  cleanup.add(() => log.close());
  const server = spawn(binary, ["--config", config, "serve"], { env, cwd: home, stdio: ["ignore", log.fd, log.fd] });
  const exited = () => server.exitCode !== null || server.signalCode !== null;
  cleanup.add(async () => {
    server.kill("SIGTERM");
    for (let i = 0; i < 50 && !exited(); i++) await sleep(100);
    if (!exited()) server.kill("SIGKILL");
    // Sessions inherit the server's environment; none may outlive the test.
    for (const pid of await processesMarked(`REDSHELL_E2E=${dir}`)) {
      try {
        process.kill(pid, "SIGKILL");
      } catch {
        // It exited since the scan.
      }
    }
  });

  const as = (token?: string) =>
    createHttp((path, init) => {
      const headers = new Headers(init.headers);
      if (token) headers.set("Authorization", `Bearer ${token}`);
      return curl(`${url}${path}`, { ...init, headers });
    });
  for (let tries = 0; !(await as().get("/api/auth/info").then(() => true, () => false)); tries++) {
    if (exited() || tries > 300) throw new Error(`the server did not start:\n${await readFile(logFile, "utf8")}`);
    await sleep(100);
  }
  const served = await fetch(`http://127.0.0.1:${port}/`).then((response) => response.text());
  if (served !== (await readFile(join(WEB, "dist", "index.html"), "utf8"))) throw new StaleBuild();

  const { device_token: token } = await as().post<SignInResponse>("/api/auth/sign-in", { ...USER, device_name: "e2e" });
  if (!token) throw new Error("no device token");
  const expireReauth = () => {
    const db = new DatabaseSync(join(config, "server.sqlite3"));
    try {
      db.exec("UPDATE browser_sessions SET reauth_at = NULL");
    } finally {
      db.close();
    }
  };
  return { url, config, project, as, device: as(token), expireReauth };
}

export async function serverBinary(): Promise<string> {
  const { stdout } = await exec("cargo", ["metadata", "--format-version", "1", "--no-deps"], { cwd: ROOT, maxBuffer: 64 << 20 });
  const metadata: unknown = JSON.parse(stdout);
  if (typeof metadata !== "object" || metadata === null || !("target_directory" in metadata) || typeof metadata.target_directory !== "string") {
    throw new Error("cargo metadata names no target directory");
  }
  return join(metadata.target_directory, "debug", "redshell-server");
}
