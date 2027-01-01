import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { on } from "node:events";
import { appendFileSync, chmodSync, closeSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, openSync, readdirSync, readFileSync, renameSync, watch, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import { gzipSync } from "node:zlib";
import { controls, settled, until } from "../steps.mjs";
import { waitUntil } from "../wait.mjs";
import { click, closeWindow, inside, key, picture, move, still, sway, type, windows } from "./desk.mjs";
import { parted } from "./record.mjs";

/** The app as its `.deb` lays it out, at the desk `desk.sh` made and on that desk's empty home.
 * The run reads the page through `drive.c` and does everything else by the desk's own keys and
 * pointer. Linux only. */
assert.equal(process.platform, "linux", "the live run drives a Linux window");
assert.ok(process.env.CA_GROUP, "desk.sh starts this");

const HERE = fileURLToPath(new URL(".", import.meta.url));
const READER = fileURLToPath(new URL("../../../../../crates/native_terminal/src/linux/reader.py", import.meta.url));
export const APP = "/usr/bin/crazyagent-desktop";
const HOST = "/crazyagent-host";
const GROUP = process.env.CA_GROUP;
export const home = process.env.HOME;
export const kept = process.env.CA_KEPT;
export const state = join(home, ".local/share/crazyagent/host");
export const logged = () => (existsSync(join(state, "host.log")) ? readFileSync(join(state, "host.log"), "utf8") : "");
const DIALOG_MS = 20_000;
/** The middle of the folder window's Choose button from its right edge and from its top edge, or its
 * bottom edge where GTK draws no title bar. */
const CHOOSE = [51, 23];
/** Two points of the page's list of places from the window's left edge and its middle, where no
 * terminal is, and how long the pointer may take to be seen there. */
const LOOKS = [[110, 0], [141, 17]];
const SEEN_MS = 5_000;
const AIM_MS = 2_000;
const ANSWER_MS = 30_000;

const library = join(home, "drive.so");
const flags = (...args) => execFileSync("pkg-config", [...args, "webkit2gtk-4.1", "gtk+-3.0"], { encoding: "utf8" }).trim().split(/\s+/u);
execFileSync("gcc", ["-std=gnu11", "-D_GNU_SOURCE", "-O2", "-shared", "-fPIC", "-Wno-deprecated-declarations", ...flags("--cflags"),
  "-o", library, join(HERE, "drive.c"), ...flags("--libs"), "-ldl"], { stdio: "inherit" });

/** Puts the stand-in harness where a person's own installs of Claude Code are found. */
export function installStandIn() {
  const bin = join(home, ".local/bin");
  mkdirSync(bin, { recursive: true });
  copyFileSync(join(HERE, "stand-in.pl"), join(bin, "claude"));
  chmodSync(join(bin, "claude"), 0o755);
}

/** Every process in the app's control group and the groups its programs made below it, each with
 * the name of its program. Output: the processes. */
export function processes() {
  const groups = [GROUP];
  const pids = [];
  for (const folder of groups) {
    try {
      for (const entry of readdirSync(folder, { withFileTypes: true })) if (entry.isDirectory()) groups.push(join(folder, entry.name));
      pids.push(...readFileSync(join(folder, "cgroup.procs"), "utf8").split("\n").filter(Boolean).map(Number));
    } catch (error) {
      if (folder === GROUP || !["ENOENT", "ENODEV"].includes(error.code)) throw error;
    }
  }
  return pids.flatMap((pid) => {
    try {
      return [{ pid, name: readFileSync(`/proc/${pid}/cmdline`, "utf8").split("\0")[0] || readFileSync(`/proc/${pid}/comm`, "utf8").trim() }];
    } catch {
      return [];
    }
  });
}

/** What a screen reader is told by the app. Input: the app's process id. Output: `ask`, which
 * gives one answer of `reader.py` or fails with the reason it gave, and `close`. */
function reader(pid) {
  const child = spawn("python3", [READER, String(pid)], { stdio: ["pipe", "pipe", "inherit"] });
  const answers = [];
  let answered = 0;
  createInterface({ input: child.stdout }).on("line", (line) => answers.push(line));
  return {
    async ask(question) {
      child.stdin.write(`${question}\n`);
      const from = answered;
      await waitUntil(`the screen reader's answer to ${question}`, () => {
        assert.equal(child.exitCode, null, "the screen reader runs");
        return answers.length > from;
      }, Boolean, ANSWER_MS);
      answered += 1;
      const { answer, error } = JSON.parse(answers[from]);
      if (error !== undefined) throw new Error(`the screen reader: ${error}`);
      return answer;
    },
    close: () => child.kill(),
  };
}

/** Starts the app. Inputs: whether to keep a copy of all that passes between it and its page, and
 * whether GTK draws its title bar under Wayland. Output: the running app's handle, its page loaded. */
export async function start({ messages = false, bar = false } = {}) {
  const drive = mkdtempSync(join(home, "drive-"));
  const log = openSync(join(kept, "shell.log"), "a");
  const given = [`LD_PRELOAD=${library}`, `CA_DRIVE=${drive}`, ...(messages ? ["CA_DRIVE_MESSAGES=1"] : []), ...(bar ? ["CA_DRIVE_BAR=1"] : [])];
  const began = process.hrtime.bigint();
  const shell = spawn("/bin/sh", ["-c", 'echo $$ > "$0/cgroup.procs" && exec env "$@"', GROUP, ...given, APP], {
    cwd: home, stdio: ["ignore", log, log],
    env: { ...process.env, PATH: "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin" },
  });
  closeSync(log);
  const ended = () => shell.exitCode !== null || shell.signalCode !== null;
  const over = new AbortController();
  shell.once("exit", () => over.abort());
  let calls = 0;
  const ask = async (kind, text) => {
    const stem = join(drive, String((calls += 1)));
    const signal = AbortSignal.any([AbortSignal.timeout(ANSWER_MS), over.signal]);
    const folder = watch(drive);
    try {
      const changes = on(folder, "change", { signal });
      writeFileSync(`${stem}.tmp`, text);
      renameSync(`${stem}.tmp`, `${stem}.${kind}`);
      while (!existsSync(`${stem}.out`)) await changes.next();
    } catch (error) {
      throw new Error(ended() ? `the app ended on ${shell.signalCode ?? shell.exitCode}` : `no answer to a ${kind}`, { cause: error });
    } finally {
      folder.close();
    }
    const reply = JSON.parse(readFileSync(`${stem}.out`, "utf8"));
    assert.equal(reply.error, undefined);
    return reply.value;
  };
  const page = (body) => ask("js", body);
  const place = async () => ask("place", "");
  /** Where the page begins on the screen: on X11 the system tells it, and under sway, which tells
   * nobody, the page says where in it the pointer is while that stands at two known points. */
  const corner = async (held) => {
    if (!sway) return [held.x + held.left, held.y + held.top];
    const window = windows(shell.pid).find((each) => each.name === "CrazyAgent");
    assert.ok(window, "the app's window is on sway's screen");
    const [left, top, , height] = inside(window);
    await page(`window.caOver = null; window.caSeen ??= addEventListener("mousemove", (event) => { window.caOver = [event.clientX, event.clientY]; }, true) ?? true; return null`);
    const corners = [];
    for (const [x, y] of LOOKS) {
      const at = [left + x, Math.round(top + height / 2) + y];
      await move(at);
      corners.push(at);
    }
    const [first, second] = corners;
    const seen = await waitUntil("the pointer seen by the page", async () => {
      await move(first);
      const one = JSON.parse(await page("return JSON.stringify(window.caOver)"));
      await move(second);
      const two = JSON.parse(await page("return JSON.stringify(window.caOver)"));
      return one !== null && two !== null && two[0] - one[0] === second[0] - first[0] && two[1] - one[1] === second[1] - first[1] ? two : null;
    }, Boolean, SEEN_MS);
    return [second[0] - seen[0], second[1] - seen[1]];
  };
  let known = { place: null, corner: null };
  const onScreen = async ([x, y]) => {
    const held = await place();
    if (known.place !== JSON.stringify(held)) known = { place: JSON.stringify(held), corner: await corner(held) };
    return [known.corner[0] + x, known.corner[1] + y];
  };
  const does = {
    async mouse(text) {
      const [x, y, held = 0, ...end] = text.split(" ").map(Number);
      assert.ok(held === 0 && end.length === 0, "no step of this run holds the button or drags");
      const at = await onScreen([x, y]);
      const under = await page(`const found = document.elementFromPoint(${x}, ${y}); return found === null ? null : (found.closest("button, a, [role]") ?? found).outerHTML.slice(0, 200)`);
      appendFileSync(join(kept, "presses.log"), `${new Date().toISOString()} page ${x},${y} screen ${at.map(Math.round)} on ${under}\n`);
      await move(at);
      await waitUntil(`the pointer over ${under}`, () => page(`
        const found = document.elementFromPoint(${x}, ${y});
        if (found !== null && found.closest("[inert]") !== null) return "a page that takes no press while something is open over it";
        return found?.matches(":hover") ? "its aim" : [...document.querySelectorAll(":hover")].at(-1)?.outerHTML.slice(0, 120) ?? "nothing of the page"`),
      (over) => over === "its aim", AIM_MS);
      await click(at);
    },
    key: (text) => type(text),
    stroke: (text) => {
      assert.ok(text.startsWith("121 "), "Page Down is the one stroke a shared step asks for");
      key("Next");
    },
  };
  const send = async (kind, text) => does[kind](text);
  const { text, shows, tap, card } = controls(page, send);
  /** The page takes no press for a moment after it drew what the press before asked for, so no one
   * hits what came under the pointer unseen. A person looks first, and so does this. */
  const looked = (press) => async (...what) => {
    await settled(app);
    await press(...what);
  };
  const app = {
    text, shows, tap: looked(tap), card: looked(card), shell, page, send, place, onScreen, began, ended, drive,
    picture: (name) => picture(join(kept, `${name}.png`)),
    windows: () => windows(shell.pid),
    async go(hash) {
      await page(`location.hash = ${JSON.stringify(hash)}; return null`);
      await settled(app);
    },
    sees: async (text) => (await page(`return document.body.innerText`)).includes(text),
    async press(name, within, then) {
      await settled(app);
      await app.tap(name, within);
      await until(`"${then}" after ${name}`, () => app.sees(then));
    },
    /** Chooses a folder in the system's window by typing its path and holds that the window
     * answers that folder. GTK opens its field for a path on the first slash and loses a letter
     * that comes before the field is drawn, so the rest waits for the field. Inputs: the path and whether Enter or the Choose button ends it. */
    async pickFolder(path, by = "Enter") {
      assert.ok(messages, "the window's answer is read from the copy of the page's messages");
      const answers = () => app.messages().filter(({ way, body }) => way === "to-page" && /^\{"(?:path|failed)":/u.test(body.toString("latin1", 0, 10)));
      const before = answers().length;
      const dialog = await waitUntil("the folder window", () => app.windows().find((each) => each.name.startsWith("Choose")), Boolean, DIALOG_MS);
      await still();
      const name = path.split("/").at(-1);
      app.picture(`folder-window-${name}`);
      const field = async (words) => waitUntil(`"${words}" in the folder window's field`, async () =>
        (await app.reader().ask("fields")).map((each) => each.text), (held) => held.includes(words), DIALOG_MS);
      type(path.slice(0, 1));
      await field(path.slice(0, 1));
      type(path.slice(1));
      await field(path);
      await still();
      app.picture(`folder-window-${name}-typed`);
      if (by === "Enter") key("Return");
      else {
        const [left, top, width, height] = inside(dialog);
        await click([left + width - CHOOSE[0], top + (sway ? CHOOSE[1] : height - CHOOSE[1])]);
      }
      await waitUntil("the folder window closed", () => !app.windows().some((each) => each.id === dialog.id), Boolean, DIALOG_MS);
      const { body } = await waitUntil("the folder window's answer", () => answers()[before], Boolean, DIALOG_MS);
      assert.deepEqual(JSON.parse(body.toString("utf8")), { path }, "the folder window answers the folder that was chosen");
    },
    messages: () => parted(readFileSync(join(drive, "messages"))),
  };
  try {
    await until("the page", () => {
      assert.ok(!ended(), `the app ended on ${shell.signalCode ?? shell.exitCode}`);
      return existsSync(join(drive, "ready"));
    });
    app.host = await until("the host", () => processes().find((each) => each.name.endsWith(HOST))?.pid);
  } catch (error) {
    shell.kill();
    throw error;
  }
  let heard = null;
  app.reader = () => (heard ??= reader(shell.pid));
  app.terminal = async () => {
    try {
      return (await app.reader().ask("terminals")).find((each) => each.showing) ?? null;
    } catch (error) {
      unread = error.message;
      return null;
    }
  };
  let last = null;
  let unread = "no terminal";
  app.terminalSays = (words) => until(`"${words}" in the terminal`, async () => {
    last = await app.terminal();
    return last !== null && last.text.includes(words) ? last : null;
  }).catch((error) => {
    throw new Error(`${error.message}, which says ${last === null ? unread : JSON.stringify(last)}`, { cause: error });
  });
  app.forget = () => heard?.close();
  return app;
}

/** Keeps the copy of what passed between an app and its page, pressed small. Input: the app. */
export function keepMessages(app) {
  const copy = join(app.drive, "messages");
  if (existsSync(copy)) writeFileSync(join(kept, `messages-${basename(app.drive)}.gz`), gzipSync(readFileSync(copy)));
}

/** Closes the app's window as a person does and waits for the app to end. Input: the app. */
export async function close(app) {
  app.forget();
  closeWindow(app.shell.pid);
  await until("the app to end", app.ended);
  assert.equal(app.shell.exitCode, 0, `the app ended on ${app.shell.signalCode ?? "an error"}`);
}
