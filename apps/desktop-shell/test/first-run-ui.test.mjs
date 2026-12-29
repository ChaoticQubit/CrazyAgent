import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PAGE = { page: "setup" };
const harness = (id, name, path = null) => ({ id, name, path, version: null, chosen: false });
const tool = (id, path = null) => ({ id, path, version: null, installable: id !== "git" });
const account = (signed_in) => ({ items: [{ id: "1", provider: "openai", label: "Main", limited: false, five_hour: null, weekly: null, signed_in }], more: false });

async function open(change = {}) {
  const state = {
    queue: [], tools: [tool("uv", "/bin/uv"), tool("node"), tool("git")],
    rows: [harness("claude-code", "Claude Code"), harness("codex", "Codex")], accounts: { items: [], more: false }, skipped: [], ...change,
  };
  const queue = (...ids) => {
    state.queue.push(...ids);
    return ok(null);
  };
  const plugin = await loadPlugin("first-run-ui", {
    "harness.list": () => ok(state.rows),
    "projects.home": () => ok({ set: state.homeSet ?? true, readable: true }),
    "owner.set_projects_folder": () => ok({}),
    "model.accounts": () => ok(state.accounts),
    "setup.status": () => ok(state.tools),
    "setup.skipped": () => ok(state.skipped),
    "setup.skip": ({ step }) => {
      state.skipped.push(step);
      return ok(null);
    },
    "setup.run": ({ id }) => queue(id),
    "installer.settings": ok({ mode: "check_and_update", when: "on_button", online: "off", install: "on" }),
    "installer.queued": () => ok(state.queue),
    "installer.last": ok(null),
    "installer.install": ({ id }) => queue(id),
    "installer.install_many": ({ ids }) => queue(...ids),
    ...state.fixtures,
  });
  const draw = async () => (await plugin.renderBoth(PAGE)).desktop.page;
  return { plugin, state, draw };
}

test("starts at tools and installs the missing one", async () => {
  const { plugin, draw } = await open();
  const page = await draw();
  assert.ok(texts(page).includes("Set up tools"));
  assert.ok(actions(page).includes("tool:node"));
  await plugin.act("tool:node");
  assert.deepEqual(plugin.calls.at(-1), ["setup.run", { id: "node" }]);
  assert.ok(texts(await draw()).includes("Waiting to install."));
});

test("goes on to harnesses, installs the picked ones, then accounts", async () => {
  const { plugin, draw } = await open();
  await plugin.act("skip:tools");
  const page = await draw();
  assert.ok(texts(page).includes("Choose your harnesses"));
  assert.ok(actions(page).includes("install-picked"));
  await plugin.act("install-picked", { "pick-claude-code": "true", "pick-codex": "true" });
  assert.deepEqual(plugin.calls.at(-1), ["installer.install_many", { ids: ["claude-code", "codex"] }]);
  await plugin.act("skip:harnesses");
  const last = await draw();
  assert.ok(texts(last).includes("Add an account"));
  assert.ok(actions(last).includes("add-open"));
  await plugin.act("skip:accounts");
  assert.deepEqual(actions(await draw()), []);
});

test("is gone once a harness is installed and an account is signed in", async () => {
  const rows = [harness("claude-code", "Claude Code", "/bin/claude"), harness("codex", "Codex")];
  const done = await open({ rows, accounts: account(true) });
  assert.deepEqual(actions(await done.draw()), []);
  const waiting = await open({ rows, accounts: account(false), tools: [tool("uv", "/bin/uv"), tool("node", "/bin/node")] });
  assert.ok(texts(await waiting.draw()).includes("Choose your harnesses"));
});

test("a refused read hides what it cannot show", async () => {
  const none = await open({ fixtures: { "harness.list": refused() } });
  assert.deepEqual(actions(await none.draw()), []);
  const partial = await open({ fixtures: { "setup.status": refused(), "model.accounts": refused() } });
  const seen = texts(await partial.draw());
  assert.ok(seen.includes("Choose your harnesses") && !seen.includes("Tools") && !seen.includes("Accounts"));
});

test("a failed install offers Try again for that harness", async () => {
  const failed = { id: "codex", ok: false, code: "installer_exit_1", output: "", ended_ms: "4" };
  const { plugin, draw } = await open({
    fixtures: { "installer.last": ({ id }) => ok(id === "codex" ? failed : null) },
  });
  await plugin.act("skip:tools");
  assert.ok(actions(await draw()).includes("install:codex"));
  await plugin.act("install:codex");
  assert.deepEqual(plugin.calls.at(-1), ["installer.install", { id: "codex" }]);
});

test("a skipped step stays skipped when the page's plugin starts again", async () => {
  const first = await open();
  await first.draw();
  await first.plugin.act("skip:tools");
  assert.deepEqual(first.plugin.calls.at(-1), ["setup.skip", { step: "tools" }]);
  const second = await open({ skipped: first.state.skipped });
  assert.ok(texts(await second.draw()).includes("Choose your harnesses"));
});

test("the accounts step has no Check again, since adding an account draws it again", async () => {
  const { draw } = await open({ skipped: ["tools", "harnesses"] });
  const page = await draw();
  assert.deepEqual(actions(page), ["add-open", "skip:accounts"]);
});

test("without a projects folder the first step is choosing it, even when the rest is done", async () => {
  const { plugin, draw } = await open({
    homeSet: false, rows: [harness("claude-code", "Claude Code", "/bin/claude")], accounts: account(true),
  });
  const page = await draw();
  assert.ok(texts(page).includes("Choose your projects folder"));
  await plugin.act("folder");
  assert.deepEqual(plugin.calls.at(-1), ["owner.set_projects_folder", {}]);
});

test("a declined folder sheet says nothing, and a refused folder says why", async () => {
  const declined = await open({ homeSet: false, fixtures: { "owner.set_projects_folder": refused("owner_declined") } });
  await declined.plugin.act("folder");
  assert.ok(!texts(await declined.draw()).some((line) => line.includes("owner_declined")));
  const unsafe = await open({ homeSet: false, fixtures: { "owner.set_projects_folder": refused("projects_home_unsafe") } });
  await unsafe.plugin.act("folder");
  assert.ok(texts(await unsafe.draw()).includes("Choose a separate folder for your projects, not your home folder or a system folder."));
});

test("the accounts step adds a subscription and signs it in on the same page", async () => {
  const methods = [{ method: "subscription", label: "Sign in with your Claude subscription", url: "hidden", url_preset: null, key: "hidden", model: "hidden" }];
  const { plugin, draw } = await open({
    rows: [harness("claude-code", "Claude Code", "/bin/claude")],
    fixtures: {
      "model.catalog": ok({ providers: [{ provider: "claude", name: "Claude", methods }] }),
      "model.add": ok("1"),
      "model.remove": ok(null),
      "harness.sign_in": ok({ state: "starting", url: "", code: "", wants_code: false, error: "" }),
      "harness.sign_in_status": ok({ state: "starting", url: "", code: "", wants_code: false, error: "" }),
      "harness.sign_in_cancel": ok(null),
    },
  });
  await plugin.act("skip:tools");
  await plugin.act("add-open");
  await plugin.act("add-pick:claude");
  await plugin.act("add-save", { "account-name": "Mine" });
  assert.ok(actions(await draw()).includes("signin-start"));
  await plugin.act("signin-start");
  assert.ok(texts(await draw()).includes("Starting sign-in..."));
  await plugin.act("skip:accounts");
  assert.ok(plugin.calls.some(([name]) => name === "model.remove"), "a skipped unsigned account is removed");
});

test("a sign-in waiting on the accounts step is redrawn by itself", async () => {
  const methods = [{ method: "subscription", label: "Sign in with Claude", url: "hidden", url_preset: null, key: "hidden", model: "hidden" }];
  const { plugin } = await open({
    rows: [harness("claude-code", "Claude Code", "/bin/claude")],
    tools: [tool("uv", "/bin/uv"), tool("node", "/bin/node"), tool("git", "/bin/git")],
    skipped: ["tools", "harnesses"],
    fixtures: {
      "model.catalog": ok({ providers: [{ provider: "claude", name: "Claude", methods }] }),
      "model.add": ok("1"),
      "harness.sign_in": ok({ state: "starting", url: "", code: "", wants_code: false, error: "" }),
      "harness.sign_in_status": ok({ state: "waiting", url: "https://claude.com/x", code: "", wants_code: false, error: "" }),
    },
  });
  const reply = async () => (await plugin.renderBoth(PAGE)).desktop;
  for (const id of ["add-open", "add-pick:claude", "signin-start"]) {
    assert.ok(actions((await reply()).page).includes(id), id);
    await plugin.act(id, { "account-name": "Mine" });
  }
  assert.ok((await reply()).kinds.includes("clock.Tick"));
});
