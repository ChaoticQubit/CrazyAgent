import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PAGE = { page: "harnesses" };
const RULES = { mode: "check_and_update", when: "on_button", online: "off", install: "on" };
const ended = (id, at, extra = {}) => ({ id, ok: true, code: null, output: "", ended_ms: String(at), ...extra });
const harness = (id, name, path = null) => ({ id, name, path, version: path === null ? null : "1.2.0", chosen: false, gone: false });
const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);
const tool = (id, path = null, installable = true) => ({ id, path, version: path === null ? null : "3", installable, other: null });

/** A fake host with a fake installer queue: an asked install waits until the test runs it. */
function world(change = {}) {
  const state = { queue: [], ends: {}, rows: [harness("claude-code", "Claude Code", "/bin/claude"), harness("codex", "Codex")], ...change };
  const queue = (...ids) => {
    state.queue.push(...ids);
    return ok(null);
  };
  return {
    state,
    fixtures: {
      "harness.list": () => ok(state.rows),
      "harness.versions": ({ id }) => ok({ id, installed: state.rows.find((row) => row.id === id).version, latest: null }),
      "harness.find": ({ id }) => ok({ id, candidates: state.candidates?.[id] ?? [], path: state.candidates?.[id]?.[0] ?? null, chosen: false }),
      "harness.choose_path": ({ id }) => ok({ id, candidates: [], path: null, chosen: true }),
      "harness.refused": ({ id }) => ok(state.open?.[id] ?? null),
      "installer.settings": ok(state.rules ?? RULES),
      "installer.save_settings": ok(null),
      "installer.queued": () => ok(state.queue),
      "installer.last": ({ id }) => ok(state.ends[id] ?? null),
      "installer.install": ({ id }) => queue(id),
      "installer.update": ({ id }) => queue(id),
      "installer.install_many": ({ ids }) => queue(...ids),
      "setup.status": ok([tool("uv", "/bin/uv"), tool("node"), tool("git", null, false)]),
      "setup.run": ({ id }) => queue(id),
    },
  };
}

async function open(change, extra = {}) {
  const { state, fixtures } = world(change);
  const plugin = await loadPlugin("installers-ui", { ...fixtures, ...extra });
  const draw = async () => (await plugin.renderBoth(PAGE)).desktop.page;
  return { plugin, state, draw };
}

test("lists each harness and tool without inventing a latest version", async () => {
  const { draw } = await open();
  const page = await draw();
  const seen = texts(page);
  for (const line of ["Claude Code", "Node.js", "git", "Install git yourself."]) {
    assert.ok(seen.includes(line), line);
  }
  assert.deepEqual(page.nodes.map((node) => node.component).find((one) => one.kind === "kv").rows.map((one) => [one.key, one.value]),
    [["Version", "1.2.0"], ["Latest", "Not checked"], ["Found at", "/bin/claude"]]);
  assert.ok(!seen.some((line) => /up to date/iu.test(line)));
  const ids = actions(page);
  for (const id of ["update:claude-code", "install:codex", "tool:all", "check"]) assert.ok(ids.includes(id), id);
  assert.ok(!ids.includes("tool:git") && !ids.includes("install:claude-code") && !ids.includes("install-many"));
});

test("a harness in a folder others can change names the folder and what to do", async () => {
  const part = "C:\\nvm4w";
  const { draw, plugin } = await open({ open: { codex: part, "claude-code": part } });
  const lines = texts(await draw()).filter((line) => line.includes(part));
  assert.deepEqual(lines, [`Codex was found, but someone else who uses this computer could change ${part}, so CrazyAgent doesn't start it. Let only you and administrators change ${part}, or install Codex again with its own installer, then select Check again.`]);
  assert.ok(plugin.calls.every(([name, input]) => name !== "harness.refused" || input.id === "codex"));
});

test("a missing tool says the owner's own copy was found and why it is not used", async () => {
  const theirs = { ...tool("uv"), other: "/home/me/.local/bin/uv" };
  const { draw } = await open({}, { "setup.status": ok([theirs, tool("node")]) });
  const seen = texts(await draw());
  assert.ok(seen.includes("Yours was found at /home/me/.local/bin/uv. CrazyAgent doesn't use it."), seen.join("\n"));
  assert.ok(seen.includes("It uses only its own copy, at a version it was tested with. Installing that leaves yours as it is."));
  assert.equal(seen.filter((line) => line.startsWith("Yours was found")).length, 1);
});

test("an install shows waiting, then installing, then how it ended", async () => {
  const { plugin, state, draw } = await open();
  await plugin.act("install:codex");
  assert.ok(plugin.calls.some(([name, input]) => name === "installer.install" && input.id === "codex"));
  assert.ok(texts(await draw()).includes("Waiting to install."));
  state.queue = [];
  assert.ok(texts(await draw()).includes("Installing now."));
  state.ends.codex = ended("codex", 5, { ok: false, code: "installer_exit_1", output: Buffer.from("npm ERR! offline").toString("base64") });
  const seen = texts(await draw());
  assert.ok(seen.includes("npm ERR! offline"));
  assert.ok(seen.some((line) => line.includes("installer_exit_1")));
  assert.ok(actions(await draw()).includes("install:codex"));
});

test("an install that found no curl or tar says what to install", async () => {
  for (const name of ["curl", "tar"]) {
    const { plugin, state, draw } = await open();
    await plugin.act("install:codex");
    state.queue = [];
    state.ends.codex = ended("codex", 5, { ok: false, code: `${name}_missing`, output: "" });
    assert.ok(texts(await draw()).includes(`CrazyAgent needs ${name} and this computer doesn't have it, so install ${name} and try again.`), name);
  }
});

test("update and tool install call their own verbs", async () => {
  const { plugin } = await open();
  await plugin.act("update:claude-code");
  assert.deepEqual(plugin.calls.at(-1), ["installer.update", { id: "claude-code" }]);
  await plugin.act("tool:all");
  assert.deepEqual(plugin.calls.at(-1), ["setup.run", { id: "node" }]);
});

test("installs several picked harnesses and skips one already waiting", async () => {
  const rows = [harness("claude-code", "Claude Code"), harness("codex", "Codex")];
  const { plugin, state, draw } = await open({ rows });
  assert.ok(actions(await draw()).includes("install-many"));
  await plugin.act("install-many", { "pick-claude-code": "true", "pick-codex": "false" });
  assert.deepEqual(plugin.calls.at(-1), ["installer.install_many", { ids: ["claude-code"] }]);
  state.queue = ["codex"];
  const before = plugin.calls.length;
  await plugin.act("install-many", { "pick-codex": "true" });
  assert.ok(!plugin.calls.slice(before).some(([name]) => name === "installer.install_many"));
});

test("settings that forbid install or update hide the buttons and a pick sends all four", async () => {
  const { plugin, draw } = await open({ rules: { ...RULES, mode: "check_only", install: "off" } });
  const ids = actions(await draw());
  assert.ok(!ids.includes("install:codex") && !ids.includes("update:claude-code"));
  await plugin.act("save:mode", RULES);
  assert.deepEqual(plugin.calls.at(-1), ["installer.save_settings", { settings: RULES }]);
  const count = plugin.calls.length;
  await plugin.act("save:mode", { ...RULES, mode: "sometimes" });
  assert.equal(plugin.calls.length, count);
});

const FIELD_IDS = ["mode", "when", "online", "install"];

test("each update setting is saved when picked, with no Save button", async () => {
  const { draw } = await open();
  const page = await draw();
  for (const id of FIELD_IDS) assert.deepEqual(found(page, id).change, { id: `save:${id}`, inputs: FIELD_IDS }, id);
  assert.ok(!texts(page).includes("Save"));
});

test("a refused setting draws the stored choice and says why under Updates", async () => {
  const { plugin, draw } = await open({}, { "installer.save_settings": refused("store_full") });
  await plugin.act("save:mode", { ...RULES, mode: "off" });
  const page = await draw();
  assert.equal(found(page, "mode").selected, 0);
  const seen = texts(page);
  const why = "Couldn't save the setting because CrazyAgent couldn't write its settings.";
  assert.ok(seen.indexOf(why) > seen.indexOf("Updates"), seen.join(" | "));
});

test("a saved setting says nothing more than the new choice", async () => {
  const { plugin, draw } = await open({}, { "installer.save_settings": ok(null) });
  await plugin.act("save:mode", RULES);
  assert.ok(!texts(await draw()).some((line) => /saved|save/iu.test(line)));
});

test("the page says whether the file it shows is the chosen one or the chosen one is gone", async () => {
  const row = (gone) => ({ ...harness("claude-code", "Claude Code", "/bin/claude"), chosen: true, gone });
  const kept = texts(await (await open({ rows: [row(false)] })).draw());
  assert.ok(kept.includes("You chose this file."), kept.join(" | "));
  const gone = texts(await (await open({ rows: [row(true)] })).draw());
  assert.ok(gone.includes("The file you chose is gone."), gone.join(" | "));
  assert.ok(!gone.includes("You chose this file."), gone.join(" | "));
});

test("a chosen file is one the search still offers", async () => {
  const { plugin, draw } = await open({ candidates: { "claude-code": ["/a/claude", "/b/claude"] } });
  assert.ok(actions(await draw()).includes("path:claude-code"));
  await plugin.act("path:claude-code", { "path-claude-code": "1" });
  assert.deepEqual(plugin.calls.at(-1), ["harness.choose_path", { id: "claude-code", path: "/b/claude" }]);
  await plugin.act("path:claude-code", { "path-claude-code": "7" });
  assert.equal(plugin.calls.at(-1)[0], "harness.find");
  await plugin.act("forget:claude-code");
  assert.deepEqual(plugin.calls.at(-1), ["harness.choose_path", { id: "claude-code", path: null }]);
});

test("a refused read says so and a refused write explains", async () => {
  const { plugin, draw } = await open({}, {
    "harness.list": refused(), "setup.status": refused(), "installer.settings": refused(),
  });
  const seen = texts(await draw());
  for (const line of ["Couldn't check harnesses.", "Couldn't check tools.", "Couldn't read the update settings."]) {
    assert.ok(seen.includes(line), line);
  }
  const second = await open({}, { "installer.install": refused("installer_queued") });
  await second.plugin.act("install:codex");
  assert.ok(texts(await second.draw()).includes("An install of this one is already waiting or running."));
  assert.equal(plugin.calls.filter(([name]) => name.startsWith("installer.install")).length, 0);
});

test("no harnesses and no tools draws the page with only its own controls", async () => {
  const { draw } = await open({ rows: [] }, { "setup.status": ok([]) });
  assert.deepEqual(actions(await draw()).sort(), ["check"]);
});

test("a Python tool is offered by name and says when uv has to come first", async () => {
  const tools = [tool("uv"), tool("graphify")];
  const { state, draw, plugin } = await open(undefined, { "setup.status": ok(tools) });
  assert.ok(actions(await draw()).includes("tool:all"));
  await plugin.act("tool:all");
  state.queue = [];
  state.ends.graphify = ended("graphify", 5, { ok: false, code: "install_uv_missing", output: "" });
  const seen = texts(await draw());
  assert.ok(seen.includes("Couldn't install graphify because uv isn't installed."), seen.join("\n"));
  assert.ok(!seen.some((line) => /agent/iu.test(line) && /graphify/iu.test(line)));
});

test("a tool that can't be installed on this computer says so and has no button", async () => {
  const tools = [tool("context-mode"), tool("graphify", null, false), tool("headroom", null, false)];
  const { draw } = await open(undefined, { "setup.status": ok(tools) });
  const page = await draw();
  const said = texts(page).filter((line) => line === "CrazyAgent can't install this one on this computer.");
  assert.equal(said.length, 2);
  const ids = actions(page);
  assert.ok(ids.includes("tool:context-mode") && !ids.includes("tool:graphify") && !ids.includes("tool:headroom"));
});

test("an install that needs Node.js first, or finds the old one in use, says so", async () => {
  for (const [code, line] of [
    ["install_node_missing", "Install Node.js from this page first."],
    ["install_in_use", "It's in use right now, so CrazyAgent kept the one you have. Close it and try again."],
  ]) {
    const { state, draw, plugin } = await open();
    await plugin.act("install:codex");
    state.queue = [];
    state.ends.codex = ended("codex", 5, { ok: false, code });
    const seen = texts(await draw());
    assert.ok(seen.some((one) => one.includes(line)), seen.join("\n"));
  }
});

test("context-mode is offered by name and says in plain words why its install failed", async () => {
  const tools = [tool("node"), tool("context-mode")];
  const reasons = [
    ["install_node_missing", "Couldn't install context-mode because Node.js isn't installed."],
    ["install_in_use", "Couldn't install context-mode because it's in use."],
    ["install_tarball_mismatch", "Couldn't install context-mode because the download isn't the release CrazyAgent checked."],
    ["install_program_mismatch", "Couldn't install context-mode because the download isn't the release CrazyAgent checked."],
  ];
  for (const [code, line] of reasons) {
    const { state, draw, plugin } = await open(undefined, { "setup.status": ok(tools) });
    await plugin.act("tool:all");
    assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.run").map(([, input]) => input.id), ["node", "context-mode"]);
    state.queue = [];
    state.ends["context-mode"] = ended("context-mode", 5, { ok: false, code, output: "" });
    const seen = texts(await draw());
    assert.ok(seen.includes(line), seen.join("\n"));
  }
});

test("a tool the app installed can be removed, and says while it waits, runs and fails", async () => {
  const tools = [tool("uv", "/s/uv"), tool("graphify", "/s/graphify"), tool("headroom"), tool("git", "/usr/bin/git", false)];
  const { state, draw, plugin } = await open(undefined, {
    "setup.status": () => ok(tools),
    "setup.remove": ({ id }) => { state.queue.push(id); return ok(null); },
  });
  const removals = (page) => actions(page).filter((id) => id.startsWith("remove:"));
  assert.deepEqual(removals(await draw()), ["remove:graphify"]);
  await plugin.act("remove:graphify");
  await plugin.act("remove:uv");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.remove").map(([, input]) => input.id), ["graphify"]);
  assert.ok(texts(await draw()).includes("Waiting to be removed."));
  assert.deepEqual(removals(await draw()), []);
  state.queue = [];
  assert.ok(texts(await draw()).includes("Removing now."));
  state.ends.graphify = ended("graphify", 5, { ok: false, code: "install_store_unavailable", output: "" });
  const failed = await draw();
  assert.ok(texts(failed).includes("Couldn't remove graphify."));
  assert.deepEqual(removals(failed), ["remove:graphify"]);
  tools[1] = tool("graphify");
  state.ends.graphify = ended("graphify", 9);
  const gone = await draw();
  assert.ok(!texts(gone).some((line) => /remov/iu.test(line)), texts(gone).join("\n"));
  assert.ok(actions(gone).includes("tool:all"));
});

test("one missing tool can be installed without the others", async () => {
  const tools = [tool("uv", "/s/uv"), tool("graphify"), tool("context-mode"), tool("git", null, false)];
  const { draw, plugin } = await open(undefined, { "setup.status": ok(tools) });
  const ids = actions(await draw()).filter((id) => id.startsWith("tool:"));
  assert.deepEqual(ids, ["tool:all", "tool:graphify", "tool:context-mode"]);
  await plugin.act("tool:graphify");
  await plugin.act("tool:git");
  await plugin.act("tool:uv");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.run").map(([, input]) => input.id), ["graphify"]);
  assert.ok(!actions(await draw()).includes("tool:graphify"));
});

const PURPOSE = "Agents use it to run commands.";
const SIZE = "The download is about 110 MB.";

test("PowerShell 7 says what it is for and its size before it is downloaded", async () => {
  const { state, draw, plugin } = await open(undefined, { "setup.status": ok([tool("powershell")]) });
  const before = texts(await draw());
  for (const line of ["PowerShell 7", "Not installed", PURPOSE, SIZE]) assert.ok(before.includes(line), line);
  await plugin.act("tool:all");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.run").map(([, input]) => input.id), ["powershell"]);
  state.queue = [];
  for (const [code, why] of [
    ["install_download_failed", "the download didn't finish"],
    ["install_checksum_mismatch", "the download isn't the release CrazyAgent checked"],
    ["install_unpack_failed", "the download couldn't be unpacked"],
    ["install_version_mismatch", "it didn't start"],
    ["install_store_unavailable", "CrazyAgent couldn't change its folder"],
  ]) {
    state.ends.powershell = ended("powershell", 5, { ok: false, code, output: "" });
    const seen = texts(await draw());
    for (const line of [`Couldn't install PowerShell 7 because ${why}.`, "Try again", SIZE]) assert.ok(seen.includes(line), seen.join("\n"));
  }
});

test("PowerShell 7 is removed only when the app installed it", async () => {
  const at = "C:\\Program Files\\PowerShell\\7\\pwsh.exe";
  const theirs = await open(undefined, { "setup.status": ok([tool("powershell", at, false)]) });
  const page = await theirs.draw();
  const seen = texts(page);
  for (const line of ["Installed", PURPOSE, "It was already on this computer, so CrazyAgent uses that one."]) assert.ok(seen.includes(line), seen.join("\n"));
  assert.ok(!seen.includes(SIZE));
  assert.ok(!actions(page).some((id) => /^tool:|powershell/u.test(id)));
  const ours = await open(undefined, {
    "setup.status": ok([tool("powershell", "C:\\s\\powershell\\pwsh.exe")]),
    "setup.remove": ok(null),
  });
  const own = await ours.draw();
  assert.ok(actions(own).includes("remove:powershell"));
  assert.ok(!texts(own).some((line) => line.includes("already on this computer")));
  await ours.plugin.act("remove:powershell");
  assert.deepEqual(ours.plugin.calls.filter(([name]) => name === "setup.remove").map(([, input]) => input.id), ["powershell"]);
});

test("without PowerShell 7 in the list nothing about it is shown or asked for", async () => {
  const ids = ["uv", "node", "graphify", "headroom", "context-mode"];
  const listed = [...ids.map((id) => tool(id)), tool("git", "/usr/bin/git", false)];
  const { state, draw, plugin } = await open(undefined, { "setup.status": ok(listed) });
  await plugin.act("tool:all");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.run").map(([, input]) => input.id), ids);
  state.queue = [];
  state.ends.uv = ended("uv", 5, { ok: false, code: "install_download_failed", output: "" });
  const seen = texts(await draw());
  assert.ok(seen.includes("Couldn't install uv."), seen.join("\n"));
  assert.ok(!seen.some((line) => /powershell|110 MB|run commands/iu.test(line)), seen.join("\n"));
});
