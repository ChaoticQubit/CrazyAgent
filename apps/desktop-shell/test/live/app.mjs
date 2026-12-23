import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { waitUntil } from "../../../desktop/test/native/golden-run.mjs";

/** Starts the real desktop shell and its host on a throwaway home, saves the pool order through
 * the Pools screen, closes the window, starts again and reads it back. The app never takes
 * focus. macOS only, from a logged-in session: `node apps/desktop-shell/test/live/app.mjs`,
 * with an optional folder for page snapshots. */
assert.equal(process.platform, "darwin", "the live run drives a macOS window");

const HERE = fileURLToPath(new URL(".", import.meta.url));
const ROOT = resolve(HERE, "../../../..");
const OWNER = userInfo().homedir;
const STEP_MS = 30_000;
const SAVED = "The account with the least weekly use goes first.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);

const run = (program, args) => execFileSync(program, args, { cwd: ROOT, encoding: "utf8" });
run("cargo", ["build", "--locked", "-p", "crazyagent-host", "-p", "crazyagent-desktop-shell"]);
const built = join(JSON.parse(run("cargo", ["metadata", "--format-version=1", "--no-deps"])).target_directory, "debug");

const home = mkdtempSync("/private/tmp/ca-live-");
const library = join(home, "drive.dylib");
run("clang", ["-dynamiclib", "-fobjc-arc", join(HERE, "drive.m"), "-framework", "AppKit", "-framework", "WebKit", "-o", library]);

const until = (what, read) => waitUntil(what, read, Boolean, STEP_MS);

const alive = (pid) => {
  try {
    return process.kill(pid, 0);
  } catch {
    return false;
  }
};

const openFiles = (pid) => run("lsof", ["-n", "-P", "-p", String(pid), "-Fn"]).split("\n")
  .filter((line) => line.startsWith("n/")).map((line) => line.slice(1));

const frontPid = () => Number(/"pid"=(\d+)/u.exec(run("lsappinfo", ["info", "-only", "pid", run("lsappinfo", ["front"]).trim()]))?.[1] ?? 0);

async function start() {
  const drive = mkdtempSync(join(home, "drive-"));
  mkdirSync(join(home, "tmp"), { recursive: true });
  const env = {
    HOME: home, CFFIXED_USER_HOME: home, TMPDIR: join(home, "tmp"), XDG_DATA_HOME: home,
    CRAZYAGENT_HOME: join(home, "legacy"), CLAUDE_CONFIG_DIR: join(home, ".claude"), CODEX_HOME: join(home, ".codex"),
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin", SHELL: "/bin/sh", CA_DRIVE: drive, DYLD_INSERT_LIBRARIES: library,
  };
  const shell = spawn(join(built, "crazyagent-desktop-shell"), [], { cwd: home, env, stdio: ["ignore", "inherit", "inherit"] });
  try {
    return await ready(shell, drive);
  } catch (error) {
    shell.kill();
    await until("the app to stop", () => shell.exitCode !== null || shell.signalCode !== null);
    throw error;
  }
}

async function ready(shell, drive) {
  let calls = 0;
  const send = async (kind, text) => {
    const stem = join(drive, String((calls += 1)));
    writeFileSync(`${stem}.tmp`, text);
    renameSync(`${stem}.tmp`, `${stem}.${kind}`);
    const reply = JSON.parse(await until(`${kind} reply`, () => existsSync(`${stem}.out`) && readFileSync(`${stem}.out`, "utf8")));
    assert.equal(reply.error, undefined);
    return reply.value;
  };
  const page = (body) => send("js", body);
  const app = {
    shell,
    page,
    send,
    text: () => page(`return document.querySelector(".frame-main")?.innerText ?? ""`),
    shows: (words) => until(`"${words}" on the page`, async () => (await app.text()).includes(words)),
    async tap(label) {
      const at = await until(`the "${label}" control`, () => page(`
        const found = [...document.querySelectorAll("button, a, [role=tab]")].find((each) => each.innerText.trim() === ${JSON.stringify(label)});
        if (!found) return null;
        found.scrollIntoView({ block: "center" });
        const box = found.getBoundingClientRect();
        return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2);`));
      await send("mouse", at);
    },
    async snapshot(name) {
      if (shots === null) return;
      const path = join(shots, `${name}.png`);
      assert.equal(await send("shot", path), path, "the page was not captured");
    },
  };
  const helpers = (await until("the page", () => existsSync(join(drive, "ready")) && readFileSync(join(drive, "ready"), "utf8"))).split(" ").map(Number);
  const host = Number(await until("the host process", () => run("ps", ["-axo", "pid=,ppid="]).split("\n")
    .map((line) => line.trim().split(/\s+/u)).find(([, parent]) => Number(parent) === shell.pid)?.[0]));
  for (const pid of [shell.pid, host, ...helpers]) {
    const theirs = openFiles(pid).filter((path) => path.startsWith(`${OWNER}/`) && !path.startsWith(`${built}/`));
    assert.deepEqual(theirs, [], `process ${pid} opens the owner's files`);
  }
  assert.notEqual(frontPid(), shell.pid, "the app took the front");
  app.host = host;
  return app;
}

async function close(app) {
  await app.send("close", "");
  await until("the app and its host to end", () => app.shell.exitCode !== null && !alive(app.host));
}

let app = null;
try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  app = await start();
  const status = await app.page(`return window.__TAURI__.core.invoke("shell_status")`);
  assert.equal(status.state, "connected");
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows("How every pool picks an account");
  assert.ok(!(await app.text()).includes(SAVED), "a fresh home has another order");
  await app.tap("Balanced");
  await until("the save, pressed again while the page drops presses after a redraw", async () => {
    await app.tap("Save for every pool");
    return (await app.text()).includes("Every pool now defaults to it.");
  });
  await app.snapshot("saved");
  await close(app);
  app = await start();
  await app.page(`location.hash = "#/settings/pools"; return null`);
  await app.shows(SAVED);
  const pools = await app.page(`return window.__TAURI__.core.invoke("host_call",
    { plugin: "models-ui", phase: "render", capability: "model.schedule", input: {} })`);
  assert.equal(pools.reply.ok?.strategy, "balanced", "the host kept the pool order");
  await app.snapshot("reopened");
  await close(app);
  app = null;
  console.log("live run passed: start, read, write, close, reopen");
} finally {
  if (app !== null) {
    app.shell.kill();
    await until("the app to stop", () => app.shell.exitCode !== null || app.shell.signalCode !== null);
  }
  rmSync(home, { recursive: true, force: true });
}
