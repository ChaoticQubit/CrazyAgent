import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import * as words from "../frontend/terminal-words.js";
import { loadPlugin, ok, texts } from "./fake-host.mjs";

const { REFUSED, RUN_REFUSED } = words;
const read = (path) => readFileSync(new URL(`../../../${path}`, import.meta.url), "utf8");
const CONSTS = read("crates/kernel/sandbox/src/profile/consts.rs");
const CODES = Array.from(CONSTS.matchAll(/^pub const [A-Z_]+: &str =\s*"((?:agents|linux)_[a-z_]+)";/gmu), (found) => found[1]);
const PAGE = new Map(Array.from(
  read("plugins/t3/agents-ui/src/words.ts").matchAll(/^ {2}([a-z_]+):\s*"((?:[^"\\]|\\.)*)"/gmu),
  (found) => [found[1], JSON.parse(`"${found[2]}"`)],
));
const DOES = /\b(?:install|open|close|set|turn on|turn off|take|restart|disconnect)\b/iu;
const INSIDER = /\b(?:namespaces?|seccomp|cgroup|control group|syscall|kernel|musl|glibc|UDP)\b/iu;

test("every reason an agent is not started on Linux says what to do next, the same in both places", () => {
  assert.ok(CODES.length >= 14, CODES.join(" "));
  for (const code of [...CODES, "agents_sandbox_refused", "exec_wrap_refused"]) {
    const said = REFUSED[code];
    assert.equal(PAGE.get(code), said, code);
    assert.match(said ?? "", /didn't start/u, code);
    assert.match(said.slice(said.search(/[:.]/u)), DOES, `${code}: ${said}`);
    assert.doesNotMatch(said, INSIDER, code);
  }
});

test("a project's shell that did not open says so itself and speaks of no agent, in the app and in its editor", () => {
  const editor = read("apps/ide-extension/src/words.ts");
  for (const code of ["agents_sandbox_refused", "exec_wrap_refused"]) {
    assert.match(words.SHELL_REFUSED?.[code] ?? "", /^The terminal didn't open\. (?![^]*\bagents?\b)/iu, code);
  }
  for (const code of CODES) {
    const said = words.SHELL_REFUSED?.[code] ?? "";
    assert.match(said, /^The terminal didn't open\. [A-Z]/u, code);
    assert.doesNotMatch(said.replaceAll(/"[^"]*"/gu, ""), /\bagents?\b|\bthem\b/iu, `${code}: ${said}`);
    assert.match(said, DOES, code);
    assert.doesNotMatch(said, INSIDER, code);
    assert.equal(RUN_REFUSED[code], said, code);
    assert.ok(editor.includes(`  ${code}: ${JSON.stringify(said)},\n`), `the editor's ${code}`);
  }
  for (const [code, said] of Object.entries(words.SHELL_REFUSED ?? {})) {
    if (!/^(The terminal didn't open|This terminal has ended)\./u.test(said) && code in REFUSED) assert.equal(said, REFUSED[code], code);
  }
});

test("the sandbox settings say that agents do not start with the Linux check off", async () => {
  const plugin = await loadPlugin("settings-ui", {
    "sandbox.settings": ok({ settings: { linux_sockets: "tcp_only", linux_supervisor: "on", linux_strict: "off" }, version: "1" }),
  });
  const { desktop } = await plugin.renderBoth({ page: "sandbox" });
  assert.ok(texts(desktop.page).some((words) => /no agent starts on Linux/iu.test(words)));
});

test("the hidden folder reasons name the list as its setting does, and where it is", () => {
  const title = /kind: "hidden", title: "([^"]+)"/u.exec(read("plugins/t3/project-ui/src/folders.ts"))[1];
  for (const code of ["linux_hidden_needs_namespaces", "linux_hidden_mounted_again", "linux_hidden_mounts_not_private"]) {
    assert.ok(REFUSED[code].includes(`off "${title}" in the project's settings, under Sandbox.`), `${code}: ${REFUSED[code]}`);
    assert.equal(PAGE.get(code), REFUSED[code], code);
  }
});

test("the Landlock reasons give both causes and what to do for each", () => {
  const ide = read("apps/ide-extension/src/words.ts");
  for (const code of ["agents_need_landlock", "agents_need_landlock_ports", "agents_git_needs_landlock"]) {
    const said = PAGE.get(code) ?? "";
    assert.match(said, /missing or turned off.*If your Linux is older,.*If it is new enough, add landlock to the lsm= list/u, code);
    assert.doesNotMatch(said, /too old/u, code);
    if (code in REFUSED) assert.equal(REFUSED[code], said, code);
    if (code === "agents_git_needs_landlock") assert.ok(ide.includes(JSON.stringify(said)), ide);
  }
});
