import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { userInfo } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { waitUntil } from "./wait.mjs";

/** The live driver: builds the real shell and host, and runs them on a throwaway home without
 * taking focus. macOS only, from a logged-in session. */
assert.equal(process.platform, "darwin", "the live run drives a macOS window");

const HERE = fileURLToPath(new URL(".", import.meta.url));
const ROOT = resolve(HERE, "../../../..");
const OWNER = userInfo().homedir;
const STEP_MS = 30_000;
const QUIET_READS = 7;
const CHANGES_SHOWN = 6;
const CHANGE_CHARS = 160;
const PAGE_DOWN = "121 \uF72D bare";
const LIST_BYTES_MAX = 64 * 1024 * 1024;
export const run = (program, args) => execFileSync(program, args, { cwd: ROOT, encoding: "utf8", maxBuffer: LIST_BYTES_MAX });
run("cargo", ["build", "--locked", "-p", "crazyagent-desktop-shell"]);
run("cargo", ["build", "--locked", "-p", "crazyagent-host", "--features", "test-support"]);
export const built = join(JSON.parse(run("cargo", ["metadata", "--format-version=1", "--no-deps"])).target_directory, "debug");

export const home = mkdtempSync("/private/tmp/ca-live-");
const library = join(home, "drive.dylib");
run("clang", ["-dynamiclib", "-fobjc-arc", join(HERE, "drive.m"), "-framework", "AppKit", "-framework", "WebKit", "-o", library]);

/** The programs a run's host finds in its own folder, linked there by name. */
const TOOLS = join(home, "tools");
mkdirSync(TOOLS);

/** Lets the run's host find one program of this computer. Inputs: its name and its file. */
export const offer = (name, file) => symlinkSync(file, join(TOOLS, name));

const tmux = ["/opt/homebrew/bin/tmux", "/usr/local/bin/tmux"].find((path) => existsSync(path));
if (tmux !== undefined) offer("tmux", tmux);

/** Reads until the answer is truthy. Inputs: what is awaited and the read. Output: the answer. */
export const until = (what, read) => waitUntil(what, read, Boolean, STEP_MS);

/** Waits until the window's size, theme and content read the same several times in a row.
 * Input: the app. Output: nothing, or a failure when the page never stops changing. */
export async function settled(app) {
  let last = null;
  let same = 0;
  let reads = 0;
  const changes = [];
  const read = async () => {
    reads += 1;
    const now = await app.page(`
    return JSON.stringify([innerWidth, innerHeight, document.documentElement.dataset.theme, document.body.innerHTML])`);
    if (last !== null && now !== last) changes.push(changed(last, now));
    same = now === last ? same + 1 : 0;
    last = now;
    return same >= QUIET_READS;
  };
  await until("the page to settle", read).catch((error) => {
    console.error(`the page changed ${changes.length} times in ${reads} reads, last:\n${changes.slice(-CHANGES_SHOWN).join("\n")}`);
    throw error;
  });
}

/** Answers yes on the owner's sheet as a person does: reads it to its end with Page Down, presses
 * its button and sees it go. Input: the app. Output: when the button was pressed, or a failure
 * with the sheet's own words for why it is not confirmed. */
export async function agree(app) {
  const sheet = async () => JSON.parse(await app.page(`
    const button = document.querySelector(".ask-panel .btn.primary");
    return JSON.stringify(button === null ? null : {
      verb: button.innerText.trim(), armed: !button.disabled, read: button.getAttribute("aria-disabled") !== "true",
      says: document.getElementById("ask-more")?.innerText ?? "" })`));
  const open = await until("the owner's sheet", async () => {
    const now = await sheet();
    return now?.armed ? now : null;
  });
  let says = open.says;
  try {
    await until("the sheet read to its end", async () => {
      const now = await sheet();
      assert.ok(now !== null, "the sheet went before it was answered");
      says = now.says;
      if (now.read) return true;
      await app.send("stroke", PAGE_DOWN);
      return false;
    });
    const pressed = Date.now();
    await app.tap(open.verb, ".ask-panel");
    await until("the sheet to close", async () => {
      const now = await sheet();
      says = now?.says ?? says;
      return now === null;
    });
    return pressed;
  } catch (error) {
    console.error(`the owner's sheet says: ${says}`);
    throw error;
  }
}

/** The part of a page that differs between two reads, with a little before it. Inputs: the two
 * reads. Output: one line naming the place, the old text and the new. */
function changed(before, after) {
  let start = 0;
  while (start < before.length && before[start] === after[start]) start += 1;
  let end = 0;
  while (end < Math.min(before.length, after.length) - start && before.at(-1 - end) === after.at(-1 - end)) end += 1;
  const cut = (text) => text.slice(start, text.length - end).slice(0, CHANGE_CHARS);
  return `after ${before.slice(Math.max(0, start - CHANGE_CHARS), start)} | ${cut(before)} | ${cut(after)}`;
}

/** The one keychain of the throwaway home, so a typed key never reaches the owner's. */
function keychain() {
  const file = join(home, "Library", "Keychains", "ca-live.keychain-db");
  mkdirSync(join(home, "Library", "Keychains"), { recursive: true });
  mkdirSync(join(home, "Library", "Preferences"), { recursive: true });
  const security = (...args) => execFileSync("/usr/bin/security", args, { env: { PATH: "/usr/bin:/bin", HOME: home }, encoding: "utf8" });
  security("create-keychain", "-p", "", file);
  security("set-keychain-settings", file);
  security("unlock-keychain", "-p", "", file);
  security("list-keychains", "-d", "user", "-s", file);
  security("default-keychain", "-d", "user", "-s", file);
  assert.equal(security("default-keychain", "-d", "user").trim(), `"${file}"`, "the throwaway home has its own keychain");
}
keychain();

/** The hosts this run started, by process id. A host outlives its window. */
const hosts = new Set();

const homeOf = (pid) => / HOME=(\S+)/u.exec(run("ps", ["-Eww", "-o", "command=", "-p", String(pid)]))?.[1];

const runningHosts = () => run("ps", ["-axo", "pid=,command="]).split("\n")
  .filter((line) => line.includes(`${built}/crazyagent-host `))
  .map((line) => Number(line.trim().split(" ", 1)[0]))
  .filter((pid) => homeOf(pid) === home);

/** What still runs on the throwaway home, such as a process its parent left behind. */
const strays = () => run("ps", ["-axo", "pid=,uid="]).split("\n").map((line) => line.trim().split(/\s+/u).map(Number))
  .filter(([pid, uid]) => uid === userInfo().uid && pid !== process.pid)
  .map(([pid]) => pid)
  .filter((pid) => {
    try {
      return homeOf(pid) === home;
    } catch {
      return false;
    }
  });

/** A process and everything started under it. */
function tree(root) {
  const table = run("ps", ["-axo", "pid=,ppid="]).split("\n").map((line) => line.trim().split(/\s+/u).map(Number));
  const found = [root];
  for (const parent of found) found.push(...table.filter(([, from]) => from === parent).map(([pid]) => pid));
  return found;
}

/** Whether a process still runs. One that ended and waits for its parent to take note does
 * not. Input: its pid. */
export const alive = (pid) => {
  try {
    return !run("ps", ["-o", "stat=", "-p", String(pid)]).trim().startsWith("Z");
  } catch {
    return false;
  }
};

/** The files a process holds open. Input: its pid. Output: the paths, none for a process that
 * ended while it was read. */
const openFiles = (pid) => {
  try {
    return run("lsof", ["-n", "-P", "-p", String(pid), "-Fn"]).split("\n")
      .filter((line) => line.startsWith("n/")).map((line) => line.slice(1));
  } catch (error) {
    if (alive(pid)) throw error;
    return [];
  }
};

export const frontPid = () => Number(/"pid"=(\d+)/u.exec(run("lsappinfo", ["info", "-only", "pid", run("lsappinfo", ["front"]).trim()]))?.[1] ?? 0);

/** Passes the first run's profile step with a typed name. Input: the app, standing on Home. */
export async function passProfile(app) {
  await app.shows("Tell CrazyAgent about you");
  await settled(app);
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Ada");
  await app.tap("Save and continue", ".frame-main");
  await app.shows("Choose your projects folder");
  await settled(app);
}

/** Leaves publishing off on the New project form, pressing its switch only when it is on, and
 * gives the name the keys again. Input: the running app, its form open. Output: nothing. */
export async function keepOffGitHub(app) {
  const find = `const found = [...document.querySelectorAll(".frame-main [role=switch]")]
    .find((each) => document.getElementById(each.getAttribute("aria-labelledby"))?.innerText === "Publish this project on GitHub");`;
  await settled(app);
  if (await app.page(`${find} return found?.getAttribute("aria-checked") === "true"`)) {
    await app.send("mouse", `${await app.page(`${find} found.scrollIntoView({ block: "center" });
      const box = found.getBoundingClientRect(); return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2)`)} 0`);
    await until("publishing off", () => app.page(`${find} return found?.getAttribute("aria-checked") === "false"`));
    await settled(app);
  }
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
}

/** Starts the shell and its host on the throwaway home, snapshots into a folder when one is
 * given. Input: the folder or null. Output: the running app's handle. */
export async function start(shots = null, extra = {}) {
  const drive = mkdtempSync(join(home, "drive-"));
  mkdirSync(join(home, "tmp"), { recursive: true });
  const env = {
    HOME: home, CFFIXED_USER_HOME: home, TMPDIR: join(home, "tmp"), XDG_DATA_HOME: home,
    CRAZYAGENT_HOME: join(home, "legacy"), CLAUDE_CONFIG_DIR: join(home, ".claude"), CODEX_HOME: join(home, ".codex"),
    PATH: "/usr/bin:/bin:/usr/sbin:/sbin", SHELL: "/bin/sh",
    CRAZYAGENT_TEST_SEARCH: `${TOOLS}:/usr/bin:/bin:/usr/sbin:/sbin`, CA_DRIVE: drive, DYLD_INSERT_LIBRARIES: library,
    ...extra,
  };
  const log = openSync(join(home, "shell.log"), "a");
  const shell = spawn(join(built, "crazyagent-desktop-shell"), [], { cwd: home, env, stdio: ["ignore", log, log] });
  closeSync(log);
  try {
    return await ready(shell, drive, shots);
  } catch (error) {
    shell.kill();
    await until("the app to stop", () => shell.exitCode !== null || shell.signalCode !== null);
    throw error;
  }
}

async function ready(shell, drive, shots) {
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
    size: (width, height) => send("size", `${width} ${height}`),
    async tap(label, within = "body", held = 0, release = "") {
      const at = await until(`the "${label}" control`, () => page(`
        const found = [...document.querySelectorAll(${JSON.stringify(within)} + " :is(button, a, [role=tab])")].find((each) => each.innerText.trim() === ${JSON.stringify(label)});
        if (!found) return null;
        found.scrollIntoView({ block: "center" });
        const box = found.getBoundingClientRect();
        return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2);`));
      await send("mouse", `${at} ${held} ${release}`.trim());
    },
    async card(label) {
      const at = await until(`the "${label}" card`, () => page(`
        const found = [...document.querySelectorAll(".frame-main button.ui-card")]
          .find((each) => each.innerText.trim().split("\\n")[0] === ${JSON.stringify(label)});
        if (!found) return null;
        found.scrollIntoView({ block: "center" });
        const box = found.getBoundingClientRect();
        return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + 12);`));
      await send("mouse", `${at} 0`);
    },
    async snapshot(name) {
      if (shots === null) return;
      const path = join(shots, `${name}.png`);
      assert.equal(await send("shot", path), path, "the page was not captured");
    },
  };
  const helpers = (await until("the page", () => existsSync(join(drive, "ready")) && readFileSync(join(drive, "ready"), "utf8"))).split(" ").map(Number);
  const host = await until("the host process", () => runningHosts()[0]);
  hosts.add(host);
  assert.equal(runningHosts().length, 1, "one host serves the throwaway home");
  app.host = host;
  app.pids = () => [shell.pid, ...tree(host), ...helpers];
  app.helpers = helpers;
  app.assertThrowaway = () => {
    for (const pid of app.pids()) {
      if (!alive(pid)) continue;
      const theirs = openFiles(pid).filter((path) => path.startsWith(`${OWNER}/`) && !path.startsWith(`${built}/`));
      assert.deepEqual(theirs, [], `process ${pid} opens the owner's files`);
    }
  };
  app.assertThrowaway();
  assert.notEqual(frontPid(), shell.pid, "the app took the front");
  app.opened = await page(`return innerWidth`);
  await app.size(900, 640);
  return app;
}

/** Closes the window and waits for the app to end. Its host stays, so agents keep running.
 * Input: the app. */
export async function close(app) {
  await app.send("close", "");
  await until("the app to end", () => app.shell.exitCode !== null || app.shell.signalCode !== null);
  assert.equal(app.shell.exitCode, 0, `the app ended on ${app.shell.signalCode ?? "an error"}`);
  assert.ok(alive(app.host), "the host outlives the window");
}

/** Asks a process to end; one that is already gone counts as ended. Input: its id. */
function end(pid) {
  try {
    process.kill(pid);
  } catch (error) {
    if (error.code !== "ESRCH") throw error;
  }
}

/** Ends every process a run left and removes the throwaway home. Input: the app still open,
 * or null. */
export async function dispose(app) {
  if (app !== null) {
    app.shell.kill();
    await until("the app to stop", () => app.shell.exitCode !== null || app.shell.signalCode !== null);
  }
  for (const host of hosts) {
    if (!alive(host)) continue;
    const started = tree(host);
    started.forEach(end);
    await until("the host and what it started to end", () => !started.some(alive));
  }
  strays().forEach(end);
  rmSync(home, { recursive: true, force: true });
}
