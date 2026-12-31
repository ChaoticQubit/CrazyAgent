import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  chmodSync, existsSync, linkSync, lstatSync, mkdirSync, readFileSync, readdirSync, readlinkSync, renameSync, symlinkSync,
  writeFileSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { waitUntil } from "./wait.mjs";
import { agree, close, dispose, home, passProfile, settled, start, until } from "./harness.mjs";
import { addClaudeAccount, assertExpected, assertNoAccountOutside, assertSealed, closeNetwork, standIn, watch } from "./stand-in.mjs";

/** Renames, moves and copies projects in the real app on a throwaway home, quits the host in
 * the middle of a copy and puts a foreign folder at its target, takes the projects folder away
 * under a move on record, loses a moved folder for good and lets the owner choose a backup of it,
 * and tries to move a project an agent works in. Every file is compared
 * by bytes, mode and link after a move and a copy, and every state is pictured dark and light.
 * macOS only, from a logged-in session, with Claude Code installed:
 * `node apps/desktop-shell/test/live/move.mjs [folder for pictures]`. */
const MANY = 80_000;
const PER_FOLDER = 500;
const LONG_MS = 240_000;
const COPY_WAITS_MS = 5000;
const DONE = "This project is in your projects folder now.";
const STILL = "Still copying. The project switches to the copy once it has been checked.";
const STOPPED = "CrazyAgent closed before the folder was moved or copied, so the project stays where it was.";
const shots = process.argv[2] === undefined ? null : resolve(process.argv[2]);
const state = join(home, "Library/Application Support/CrazyAgent/host");
const projects = join(home, "Projects");
const work = join(home, "work");
const answer = join(home, "answer");

/** Makes a project folder with every kind of entry a move has to keep. Inputs: its path and
 * how many small files it also holds. */
function fixture(folder, many = 0) {
  mkdirSync(join(folder, "empty"), { recursive: true });
  mkdirSync(join(folder, "private"), { mode: 0o700 });
  writeFileSync(join(folder, "notes.txt"), "uncommitted work\n");
  writeFileSync(join(folder, ".hidden"), "hidden\n");
  writeFileSync(join(folder, "name with spaces é.txt"), "unicode\n");
  writeFileSync(join(folder, "run.sh"), "#!/bin/sh\necho hi\n");
  chmodSync(join(folder, "run.sh"), 0o755);
  writeFileSync(join(folder, "locked.txt"), "read only\n");
  chmodSync(join(folder, "locked.txt"), 0o444);
  writeFileSync(join(folder, "private/key"), "secret\n", { mode: 0o600 });
  writeFileSync(join(folder, "blob.bin"), Buffer.from(Array.from({ length: 2 << 20 }, (_, at) => (at * 31 + 7) & 0xff)));
  linkSync(join(folder, "notes.txt"), join(folder, "hard-link.txt"));
  symlinkSync("notes.txt", join(folder, "relative-link"));
  symlinkSync("nowhere", join(folder, "dangling-link"));
  symlinkSync(join(home, "outside.txt"), join(folder, "outside-link"));
  for (let at = 0; at < many; at += 1) {
    const sub = join(folder, "many", String(Math.floor(at / PER_FOLDER)));
    if (at % PER_FOLDER === 0) mkdirSync(sub, { recursive: true });
    writeFileSync(join(sub, `${at}.txt`), `file ${at}\n`.repeat(8));
  }
}

/** Makes a folder a repository with one commit under a made-up name, as an agent needs. */
function commit(folder) {
  const made = {
    HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid",
    GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid",
  };
  for (const words of [["init", "-q"], ["add", "."], ["commit", "-qm", "start"]]) {
    execFileSync("/usr/bin/git", ["-C", folder, ...words], { env: made });
  }
}

/** Every entry below a folder: its path, kind, mode and bytes or link target. */
function manifest(root) {
  const found = [];
  const walk = (at) => {
    const path = join(root, at);
    const stat = lstatSync(path);
    const mode = (stat.mode & 0o7777).toString(8);
    if (stat.isSymbolicLink()) found.push(`${at} link ${mode} ${readlinkSync(path)}`);
    else if (stat.isDirectory()) {
      found.push(`${at} folder ${mode}`);
      for (const name of readdirSync(path).sort()) walk(join(at, name));
    } else found.push(`${at} file ${mode} ${createHash("sha256").update(readFileSync(path)).digest("hex")}`);
  };
  walk(".");
  return found;
}

/** Holds two manifests equal and says how many entries were compared. */
function same(what, now, before) {
  const [had, has] = [new Set(before), new Set(now)];
  const lost = before.filter((line) => !has.has(line));
  const added = now.filter((line) => !had.has(line));
  assert.deepEqual({ lost: lost.slice(0, 8), added: added.slice(0, 8) }, { lost: [], added: [] }, what);
  console.log(`${what}: ${now.length} entries equal by bytes, modes and links`);
}

const alive = (pid) => {
  try {
    return !execFileSync("/bin/ps", ["-o", "stat=", "-p", String(pid)], { encoding: "utf8" }).trim().startsWith("Z");
  } catch {
    return false;
  }
};

/** Ends the host of a closed app and waits until it is gone. Input: its process id. */
async function quit(host) {
  process.kill(host);
  await waitUntil("the host to end", () => !alive(host), Boolean, LONG_MS);
}

let app = null;
let watched = null;
const model = await standIn();

const go = async (hash) => {
  await app.page(`location.hash = ${JSON.stringify(hash)}; return null`);
  await settled(app);
};
const sees = async (words) => (await app.page(`return document.body.innerText`)).includes(words);
const shown = async (words, limit = 30_000) => waitUntil(`"${words}" on the page`, () => sees(words), Boolean, limit)
  .catch(async (error) => { console.error(await app.page(`return document.body.innerText`)); throw error; });
const press = async (name, within, then) => {
  await settled(app);
  await app.tap(name, within);
  await shown(then);
};
const shot = async (name) => {
  for (const theme of ["light", "dark"]) {
    await app.page(`document.documentElement.dataset.theme = ${JSON.stringify(theme)}; return null`);
    await settled(app);
    await toMove();
    await app.snapshot(`${name}-${theme}`);
  }
};
const settings = (id) => go(`#/project/${id}/settings`);
const toMove = () => app.page(`
  [...document.querySelectorAll(".frame-main h1, .frame-main h2, .frame-main h3, .frame-main h4")]
    .find((each) => each.innerText.trim() === "Move into your projects folder")?.scrollIntoView();
  return null`);

/** Presses a control that asks the owner first, pictures the question and confirms it. */
const confirm = async (label, name) => {
  await settled(app);
  await app.tap(label, ".frame-main");
  await until("the owner's question", () => app.page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
  await shot(`${name}-ask`);
  const yes = await app.page(`return document.querySelector(".ask-panel .btn.primary").innerText.trim()`);
  const agreed = Date.now();
  await app.tap(yes, ".ask-panel");
  return agreed;
};

/** Adds a folder as a project where it is. Input: the folder. Output: the project's id. */
async function add(folder) {
  writeFileSync(answer, folder);
  await go("#/home");
  await press("Add an existing folder", ".frame-main", "Use where it is");
  await app.tap("Use where it is", ".frame-main");
  await settled(app);
  if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await agree(app);
  await shown("is added.");
  await press("Open project", ".frame-main", "Quick info");
  const id = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(id, null, `${folder} opened`);
  return id;
}

/** Puts a move on record for a project and renames its folder, as a host that ends right after
 * the rename leaves it. Inputs: the project id and the folder's two paths. */
function halfMoved(id, from, to) {
  const { dev, ino } = lstatSync(from);
  const quoted = (text) => `'${text.replaceAll("'", "''")}'`;
  execFileSync("/usr/bin/sqlite3", [join(state, "engine.db"), `BEGIN;
    INSERT INTO fs_home_project_moves (exchange, request, project, origin, target, mode)
      VALUES (1, 'move-1', ${quoted(id)}, ${quoted(from)}, ${quoted(to)}, 'move');
    INSERT INTO fs_home_project_move_marks (exchange, device, inode, made_ns) VALUES (1, ${dev}, ${ino}, NULL);
    COMMIT;`]);
  renameSync(from, to);
}

try {
  if (shots !== null) mkdirSync(shots, { recursive: true });
  mkdirSync(projects);
  mkdirSync(work);
  writeFileSync(join(home, "outside.txt"), "outside\n");
  fixture(join(work, "alpha"));
  fixture(join(work, "beta"), MANY);
  fixture(join(work, "gamma"));
  commit(join(work, "gamma"));
  fixture(join(work, "delta"), MANY);
  fixture(join(work, "epsilon"));
  fixture(join(work, "zeta"));
  writeFileSync(answer, projects);
  const answers = { CRAZYAGENT_TEST_FOLDER_ANSWER: answer };
  app = await start(shots, answers);
  watched = await watch(() => app?.pids() ?? []);
  await passProfile(app);
  await press("Choose folder", ".frame-main", "Set up tools");
  await press("Skip for now", ".frame-main", "Choose your harnesses");
  await press("Skip for now", ".frame-main", "Add an account");

  const alpha = await add(join(work, "alpha"));
  const beta = await add(join(work, "beta"));
  const gamma = await add(join(work, "gamma"));
  const delta = await add(join(work, "delta"));
  const epsilon = await add(join(work, "epsilon"));
  const zeta = await add(join(work, "zeta"));

  await settings(alpha);
  await shown("This project's folder is outside your projects folder.");
  await app.page(`const field = document.querySelector(".frame-main input"); field.focus(); field.select(); return null`);
  await app.send("key", "Alpha renamed");
  await press("Rename", ".frame-main", "Alpha renamed");
  await shown("The project's folder keeps its name.");
  assert.ok(existsSync(join(work, "alpha")), "a rename leaves the folder's name");
  await shot("renamed");

  const alphaBefore = manifest(join(work, "alpha"));
  await confirm("Move", "move");
  await shown("Moved into your projects folder.");
  await shot("moved");
  assert.ok(!existsSync(join(work, "alpha")), "the old folder was renamed away");
  same("alpha after the move", manifest(join(projects, "alpha")), alphaBefore);
  const linked = (folder) => lstatSync(join(folder, "notes.txt")).ino === lstatSync(join(folder, "hard-link.txt")).ino;
  console.log(`a hard link stays one file after a move: ${linked(join(projects, "alpha"))}`);

  const betaBefore = manifest(join(work, "beta"));
  await settings(beta);
  const began = await confirm("Copy", "copy");
  await shown(STILL, LONG_MS);
  console.log(`the page said the copy goes on ${Date.now() - began} ms after the owner agreed`);
  assert.ok(Date.now() - began >= COPY_WAITS_MS, "the copy took over 5 seconds");
  await shot("copying");
  await settings(gamma);
  await app.tap("Move", ".frame-main");
  await shown("Another project is being moved. Try again when it has finished.");
  await shot("move-while-copying");
  await settings(beta);
  await shown(DONE, LONG_MS);
  console.log(`the copy of ${betaBefore.length} entries ended after ${Date.now() - began} ms`);
  await shot("copied");
  same("beta's original after the copy", manifest(join(work, "beta")), betaBefore);
  same("beta's copy", manifest(join(projects, "beta")), betaBefore);
  console.log(`a hard link stays one file in a copy: ${linked(join(projects, "beta"))}`);

  const deltaBefore = manifest(join(work, "delta"));
  await settings(delta);
  await confirm("Copy", "copy-to-stop");
  await shown(STILL, LONG_MS);
  const staged = () => readdirSync(projects).filter((name) => name.startsWith(".crazyagent-adding-"));
  assert.equal(staged().length, 1, "the copy is made beside its target");
  const first = app.host;
  await close(app);
  app = null;
  await quit(first);
  assert.ok(!existsSync(join(projects, "delta")), "the copy had not taken its name");
  console.log(`the host ended with a half copy left: ${staged().join(", ")}`);
  mkdirSync(join(projects, "delta"));
  writeFileSync(join(projects, "delta/theirs.txt"), "somebody else's\n");
  const theirs = manifest(join(projects, "delta"));
  app = await start(shots, answers);
  assert.notEqual(app.host, first, "a new host serves the app");
  await settings(delta);
  await shown(STOPPED);
  await shot("stopped");
  assert.deepEqual(staged(), [], "the half copy is tidied up");
  same("the foreign folder at the target", manifest(join(projects, "delta")), theirs);
  same("delta's original after the stopped copy", manifest(join(work, "delta")), deltaBefore);
  await settled(app);
  await app.tap("Copy", ".frame-main");
  await shown("Your projects folder already has a folder with this name. Nothing was copied.");
  await shot("foreign-at-target");
  same("the foreign folder after Copy was tried", manifest(join(projects, "delta")), theirs);

  const epsilonBefore = manifest(join(work, "epsilon"));
  const second = app.host;
  await close(app);
  app = null;
  await quit(second);
  halfMoved(epsilon, join(work, "epsilon"), join(projects, "epsilon"));
  const away = join(home, "Projects.away");
  renameSync(projects, away);
  app = await start(shots, answers);
  await settings(epsilon);
  await shown("The disk with this project is not there. Connect it and the move finishes by itself.");
  await shot("disk-away");
  renameSync(away, projects);
  const back = Date.now();
  await shown(DONE, LONG_MS);
  console.log(`the move was settled ${Date.now() - back} ms after the folder came back, with no press`);
  await shot("disk-back");
  same("epsilon after its disk came back", manifest(join(projects, "epsilon")), epsilonBefore);

  const zetaBefore = manifest(join(work, "zeta"));
  const third = app.host;
  await close(app);
  app = null;
  await quit(third);
  halfMoved(zeta, join(work, "zeta"), join(projects, "zeta"));
  renameSync(join(projects, "zeta"), join(home, "zeta.gone"));
  const backup = join(work, "zeta from backup");
  execFileSync("/bin/cp", ["-a", join(home, "zeta.gone"), backup]);
  app = await start(shots, answers);
  await settings(zeta);
  await shown("This project's folder is neither where it was nor in your projects folder.");
  await shot("lost");
  writeFileSync(answer, join(projects, "alpha"));
  await settled(app);
  await app.tap("Choose the folder", ".frame-main");
  await shown("In your projects folder, the folder has to have the project's own folder name.");
  await shot("lost-wrong-folder");
  writeFileSync(answer, backup);
  await confirm("Choose the folder", "lost-choose");
  await shown("This project uses the folder you chose.");
  await shot("lost-chosen");
  same("the backup after it was chosen", manifest(backup), zetaBefore);
  await confirm("Move", "lost-then-move");
  await shown("Moved into your projects folder.");
  same("the backup after the move that was refused before", manifest(join(projects, "zeta")), zetaBefore);

  await closeNetwork({ agree, app, go, settled, until }, gamma);
  await addClaudeAccount({ app, go, press, settled, until }, state, model.url);
  const gammaBefore = manifest(join(work, "gamma"));
  await go(`#/project/${gamma}/agents`);
  await until("the task field", () => app.page(`return document.querySelector(".frame-main textarea:not(.terminal-box *)") !== null`));
  await settled(app);
  await app.page(`document.querySelector(".frame-main textarea:not(.terminal-box *)").focus(); return null`);
  await app.send("key", "say hi");
  await press("Start agent", ".frame-main", "Running");
  await shot("agent-running");
  await settings(gamma);
  await app.tap("Move", ".frame-main");
  await shown("An agent works in this project, or its work isn't accepted yet. Accept or discard it first.");
  await shot("agent-refuses-move");
  await settled(app);
  await app.tap("Copy", ".frame-main");
  await shown("An agent works in this project");
  assert.ok(!existsSync(join(projects, "gamma")), "nothing was moved or copied");
  const own = (lines) => lines.filter((line) => !/^(\.git|\.crazyagent)[ /]/u.test(line));
  same("gamma's own files after the refusals", own(manifest(join(work, "gamma"))), own(gammaBefore));
  console.log("a project with an agent at work was refused with a reason, for Move and for Copy");

  assertSealed(state, model.url);
  assertNoAccountOutside(state);
  assertExpected(model.sent);
  await watched.assertNone();
  console.log("live run passed: rename, move, a long copy, a stopped copy with a foreign folder, a disk that came back, a lost folder chosen again, and a refusal under an agent");
} catch (error) {
  console.log(app === null ? "no app" : await app.text().catch(() => ""));
  const log = join(state, "host.log");
  console.log(existsSync(log) ? readFileSync(log, "utf8").slice(-3000) : "no host log");
  throw error;
} finally {
  watched?.close();
  model.close();
  await dispose(app);
}
