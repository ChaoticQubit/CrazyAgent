import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { createConnection } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const { gitRelay } = require("../out/git-relay.js");
const FORWARD = fileURLToPath(new URL("../out/git-forward.js", import.meta.url));
const NONE = { GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1", GIT_AUTHOR_NAME: "o", GIT_AUTHOR_EMAIL: "o@example.invalid", GIT_COMMITTER_NAME: "o", GIT_COMMITTER_EMAIL: "o@example.invalid" };
/** What the program that starts the forwarder tells it of a command. */
const told = (kind, lead = 0, self = "/usr/bin/false") => ({ CRAZYAGENT_IDE_GIT_KIND: kind, CRAZYAGENT_IDE_GIT_LEAD: String(lead), CRAZYAGENT_IDE_GIT_SELF: self });
const ok = (data) => ({ kind: "ok", data });

/** A project with one commit, a relay over `answer` and the way to run the forwarder. */
function place(t, answer) {
  const top = realpathSync(mkdtempSync(join(tmpdir(), "ca-f-")));
  const project = join(top, "p");
  mkdirSync(project);
  const git = (...args) => execFileSync("git", args, { cwd: project, env: { ...process.env, ...NONE }, encoding: "utf8" }).trimEnd();
  git("init", "-q", "-b", "main");
  writeFileSync(join(project, "a.txt"), "one\n");
  git("add", ".");
  git("commit", "-q", "-m", "first");
  const calls = [];
  const env = { CRAZYAGENT_IDE_SOCKET: join(top, "ide.sock") };
  const relay = gitRelay(async (name, args) => {
    calls.push([name, args]);
    return answer(name, args, { top, project });
  }, env);
  t.after(() => {
    relay.forEach((each) => each.dispose());
    rmSync(top, { recursive: true, force: true });
  });
  const start = (args, more = {}) => spawn(process.execPath, [FORWARD, ...args], {
    cwd: project, env: { ...process.env, ...NONE, ...env, CRAZYAGENT_IDE_GIT_REAL: "git", ...told("local"), ...more }, stdio: ["ignore", "pipe", "pipe"],
  });
  const ended = (child) => new Promise((done) => {
    let said = "";
    child.stderr.on("data", (text) => (said += text));
    child.on("close", (code) => done({ code, said }));
  });
  return { top, project, git, calls, env, relay, start, ended, run: (args, more) => ended(start(args, more)) };
}

/** A host that holds the index and puts what a command left in its place. */
function holding(name, args, { top, project }) {
  const index = join(top, "hold", "index");
  if (name === "ide.git_begin") {
    mkdirSync(join(top, "hold"));
    return ok({ hold: "h", index });
  }
  if (name === "ide.git_end") {
    copyFileSync(index, join(project, ".git/index"));
    return ok({ job: "j" });
  }
  return ok(name === "ide.git_wait" ? { done: true, left: null } : null);
}

function line(env, text) {
  return new Promise((done) => {
    let held = "";
    const connection = createConnection(env.CRAZYAGENT_IDE_GIT_SOCKET, () => connection.write(text));
    connection.on("data", (chunk) => (held += chunk));
    connection.on("error", () => done(held));
    connection.on("close", () => done(held));
  });
}

test("the relay carries only the calls of git, and only with its secret", async (t) => {
  const { env, calls } = place(t, () => ok(null));
  const secret = env.CRAZYAGENT_IDE_GIT_SECRET;
  assert.match(secret, /^[0-9a-f]{64}$/);
  for (const asked of [
    { secret: "0".repeat(64), name: "git_begin", args: {} },
    { name: "git_begin", args: {} },
    { secret, name: "send", args: {} },
    { secret, name: "ide.git_begin", args: {} },
    { secret, name: "git_begin", args: null },
  ]) assert.equal(await line(env, `${JSON.stringify(asked)}\n`), "");
  assert.equal(await line(env, "x\n"), "");
  assert.equal(await line(env, "x".repeat(61 * 1024)), "");
  assert.deepEqual(calls, []);
  assert.equal(await line(env, `${JSON.stringify({ secret, name: "git_keep", args: { hold: "h" } })}\n`), '{"kind":"ok","data":null}\n');
  assert.deepEqual(calls, [["ide.git_keep", { hold: "h" }]]);
});

test("an editor with full access or without a host has no relay", () => {
  const full = { CRAZYAGENT_IDE_SOCKET: "/x/s", CRAZYAGENT_IDE_ACCESS: "full" };
  assert.deepEqual(gitRelay(async () => ok(null), full), []);
  assert.deepEqual(gitRelay(undefined, { CRAZYAGENT_IDE_SOCKET: "/x/s" }), []);
  assert.equal(full.CRAZYAGENT_IDE_GIT_SECRET, undefined);
});

test("a closed relay forgets its secret and git says the editor is not connected", async (t) => {
  const app = place(t, holding);
  const held = { ...app.env };
  app.relay.forEach((each) => each.dispose());
  assert.equal(app.env.CRAZYAGENT_IDE_GIT_SECRET, undefined);
  const { code, said } = await app.run(["add", "a.txt"], held);
  assert.equal(code, 128);
  assert.match(said, /^fatal: The editor is not connected to CrazyAgent/);
});

test("staging goes through the host's hold and a command that stages nothing drops it", async (t) => {
  const app = place(t, holding);
  writeFileSync(join(app.project, "b.txt"), "two\n");
  assert.deepEqual(await app.run(["add", "b.txt"]), { code: 0, said: "" });
  assert.equal(app.git("diff", "--cached", "--name-only"), "b.txt");
  assert.deepEqual(app.calls[0], ["ide.git_begin", { folder: app.project }]);
  assert.ok(!existsSync(join(app.top, "hold")), "the private copy is removed");
  app.calls.length = 0;
  assert.equal((await app.run(["clean", "-n"])).code, 0);
  assert.deepEqual(app.calls.map(([name]) => name), ["ide.git_begin", "ide.git_drop"]);
});

test("a hold without a whole path to its index runs nothing and removes nothing", async (t) => {
  for (const index of [undefined, "index", 7]) {
    const app = place(t, (name) => ok(name === "ide.git_begin" ? { hold: "h", index } : { done: true, left: null }));
    writeFileSync(join(app.project, "b.txt"), "two\n");
    assert.equal((await app.run(["add", "b.txt"])).code, 128);
    assert.ok(existsSync(join(app.project, "b.txt")), "the project is as it was");
    assert.deepEqual(app.calls.map(([name]) => name), ["ide.git_begin", "ide.git_drop"]);
  }
});

test("a fetch whose folder has no whole path takes nothing over and removes nothing", async (t) => {
  for (const folder of [undefined, "came", 7, ""]) {
    const app = place(t, (name) => ok(name === "ide.git_wait" ? { done: true, left: { code: 0, folder } } : { job: "j" }));
    for (const name of ["came", "undefined", "7"]) {
      mkdirSync(join(app.project, name));
      writeFileSync(join(app.project, name, "refs"), `${app.git("rev-parse", "HEAD")} refs/remotes/origin/new\n`);
    }
    const { code, said } = await app.run(["fetch"], told("remote"));
    assert.equal(code, 128);
    assert.match(said, /did not say where it left what came/);
    for (const name of ["came", "undefined", "7"]) assert.ok(existsSync(join(app.project, name, "refs")), "the project is as it was");
    assert.equal(app.git("for-each-ref", "refs/remotes"), "");
  }
});

test("a refusal of the host is what git says, and a commit that ran says so", async (t) => {
  let refuse = "ide.git_begin";
  const app = place(t, (name, args, at) => (name === refuse ? ok({ refused: "Not now." }) : holding(name, args, at)));
  assert.deepEqual(await app.run(["add", "a.txt"]), { code: 128, said: "fatal: Not now.\n" });
  refuse = "ide.git_end";
  writeFileSync(join(app.project, "a.txt"), "two\n");
  const { code, said } = await app.run(["commit", "-q", "-a", "-m", "x"]);
  assert.equal(code, 128);
  assert.equal(said, "fatal: git ran, but what it staged could not be put into the project: Not now.\n");
});

test("git and what it starts never see the secret or the way to the host", async (t) => {
  const app = place(t, holding);
  const seen = join(app.top, "seen");
  writeFileSync(join(app.project, ".git/hooks/pre-commit"), `#!/bin/sh\nenv > '${seen}'\n`, { mode: 0o755 });
  assert.equal((await app.run(["commit", "-q", "--allow-empty", "-m", "x"], { GIT_DIR: "/nowhere" })).code, 0);
  const env = execFileSync("cat", [seen], { encoding: "utf8" });
  assert.ok(!env.includes("CRAZYAGENT_IDE_GIT_") && !env.includes("/nowhere"));
  assert.ok(env.includes("GIT_INDEX_FILE="));
});

test("a stopped push is given up at the host", async (t) => {
  let waits;
  const begun = new Promise((done) => (waits = done));
  let stopped;
  const given = new Promise((done) => (stopped = done));
  const app = place(t, async (name, args) => {
    if (name === "ide.git_run") return ok({ job: "j" });
    if (name === "ide.git_stop") stopped(args);
    if (name === "ide.git_wait") {
      waits();
      await given;
      return ok({ done: false });
    }
    return ok(null);
  });
  const child = app.start(["push", "origin", "main"], told("remote"));
  const end = app.ended(child);
  await begun;
  child.kill("SIGTERM");
  assert.deepEqual(await given, { job: "j" });
  assert.notEqual((await end).code, 0);
  const [, asked] = app.calls.find(([name]) => name === "ide.git_run");
  assert.deepEqual(asked, { args: ["push", "origin", "main"], folder: app.project, have: [app.git("rev-parse", "HEAD")] });
});

test("an alias is started anew as the words it stands for, and a program or no alias is not", async (t) => {
  const app = place(t, holding);
  const [self, seen] = [join(app.top, "self"), join(app.top, "seen")];
  writeFileSync(self, `#!/bin/sh\nprintf '%s\\n' "$CRAZYAGENT_IDE_GIT_ALIASES" "$@" > '${seen}'\nexit 3\n`, { mode: 0o755 });
  app.git("config", "alias.lg", `log  --format='%h "%s"' "a \\"b" c\\ d ''`);
  app.git("config", "alias.run", "!touch ran");
  app.git("config", "alias.open", "log 'x");
  app.git("config", "alias.none", " ");
  const other = (lead, more) => ({ ...told("other", lead, self), ...more });
  assert.equal((await app.run(["-C", ".", "lg", "-1"], other(2))).code, 3);
  assert.deepEqual(readFileSync(seen, "utf8").split("\n").slice(0, -1), ["1", "-C", ".", "log", '--format=%h "%s"', 'a "b', "c d", "", "-1"]);
  rmSync(seen);
  assert.equal((await app.run(["-c", "alias.p.command=push", "p", "origin"], other(2))).code, 3);
  assert.deepEqual(readFileSync(seen, "utf8").split("\n").slice(0, -1), ["1", "-c", "alias.p.command=push", "push", "origin"]);
  rmSync(seen);
  for (const [words, more] of [
    [["run"], {}], [["open"], {}], [["none"], {}], [["submodule", "update"], {}], [["--attr-source", "status", "push"], {}],
    [["lg"], { CRAZYAGENT_IDE_GIT_ALIASES: "10" }], [["lg"], { CRAZYAGENT_IDE_GIT_ALIASES: "x" }],
  ]) {
    const { code, said } = await app.run(words, other(0, more));
    assert.equal(code, 128, words[0]);
    assert.match(said, /^fatal: The editor (does not|cannot) /);
  }
  assert.ok(!existsSync(seen) && !existsSync(join(app.project, "ran")));
  assert.deepEqual(app.calls, []);
});
