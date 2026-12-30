import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PAGE = { page: "setup" };
const harness = (id, name, path = null) => ({ id, name, path, version: null, chosen: false });
const tool = (id, path = null) => ({ id, path, version: null, installable: id !== "git", other: null });
const account = (signed_in) => ({ items: [{ id: "1", provider: "openai", label: "Main", limited: false, five_hour: null, weekly: null, signed_in }], more: false });

async function open(change = {}) {
  const state = {
    queue: [], tools: [tool("uv", "/bin/uv"), tool("node"), tool("git")],
    rows: [harness("claude-code", "Claude Code"), harness("codex", "Codex")], accounts: { items: [], more: false }, skipped: [], name: "Ada", ...change,
  };
  const queue = (...ids) => {
    state.queue.push(...ids);
    return ok(null);
  };
  const plugin = await loadPlugin("first-run-ui", {
    "harness.list": () => ok(state.rows),
    "settings.profile": () => ok({ name: state.name, role: "", bio: "", preferred_stack: [], detail: "terse", initiative: "ask_first" }),
    "app_settings.save_profile": ({ profile }) => {
      state.name = profile.name;
      return ok(null);
    },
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
  assert.ok(actions(page).includes("tool:all"));
  await plugin.act("tool:all");
  assert.deepEqual(plugin.calls.at(-1), ["setup.run", { id: "node" }]);
  assert.ok(texts(await draw()).includes("Waiting to install."));
});

test("the steps are chips, the done ones green, with how far the owner is", async () => {
  const { draw } = await open({ tools: [tool("uv", "/bin/uv")] });
  const chips = (await draw()).nodes.map(({ component }) => component).filter(({ kind }) => kind === "status_chip");
  assert.deepEqual(chips.slice(0, 4).map(({ text, tone }) => [text, tone]),
    [["Profile: done", "success"], ["Tools: done", "success"], ["Harnesses", "accent"], ["Accounts", "normal"]]);
  assert.ok(texts(await draw()).includes("Step 3 of 4"));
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

const failure = (id, code, output = "") => ({ id, ok: false, code, output: Buffer.from(output).toString("base64"), ended_ms: "7" });
const bare = [tool("uv"), tool("node"), tool("git", "/bin/git")];
const kept = async (plugin, keep) => (await plugin.renderBoth({ ...PAGE, ...(keep === undefined ? {} : { keep }) })).desktop;

test("one press sets up every missing tool and the page follows until the next step opens", async () => {
  const { plugin, state, draw } = await open({ tools: bare });
  const first = await draw();
  assert.deepEqual(actions(first), ["tool:all", "skip:tools"]);
  assert.ok(texts(first).includes("Set up tools"));
  assert.ok(!plugin.calls.some(([name]) => name === "setup.run"), "nothing is installed before the press");
  await plugin.act("tool:all");
  assert.deepEqual(plugin.calls.filter(([name]) => name === "setup.run").map(([, input]) => input.id), ["uv", "node"]);
  state.queue = ["node"];
  const running = await kept(plugin);
  assert.ok(texts(running.page).includes("Installing now.") && texts(running.page).includes("Waiting to install."));
  assert.deepEqual(actions(running.page), ["skip:tools"]);
  assert.ok(running.kinds.includes("clock.Tick"));
  state.queue = [];
  state.tools = [tool("uv", "/bin/uv"), tool("node", "/bin/node"), tool("git", "/bin/git")];
  const next = await kept(plugin);
  assert.ok(texts(next.page).includes("Choose your harnesses"));
  assert.ok(!next.kinds.includes("clock.Tick"));
});

test("no step offers Check again", async () => {
  for (const change of [{ tools: bare }, { skipped: ["tools"] }, { skipped: ["tools", "harnesses"] }]) {
    const { draw } = await open(change);
    assert.ok(!actions(await draw()).includes("check"));
  }
});

test("an install still running when the app closed shows as running after it opens again", async () => {
  const first = await open({ tools: bare });
  await first.draw();
  await first.plugin.act("tool:all");
  const { keep } = await kept(first.plugin);
  const second = await open({ tools: bare });
  const again = await kept(second.plugin, keep);
  assert.equal(texts(again.page).filter((line) => line === "Installing now.").length, 2);
  assert.deepEqual(actions(again.page), ["skip:tools"]);
});

test("a tool the host already has under way counts as asked", async () => {
  const { plugin } = await open({ tools: bare, fixtures: { "setup.run": refused("installer_queued") } });
  await plugin.act("tool:all");
  const drawn = await kept(plugin);
  assert.ok(texts(drawn.page).includes("Installing now."));
  assert.ok(!texts(drawn.page).some((line) => line.includes("installer_queued") || line.includes("already")));
});

test("a failed tool install is one sentence with one way on", async () => {
  const ends = {};
  const { plugin, state, draw } = await open({ tools: bare, fixtures: { "installer.last": ({ id }) => ok(ends[id] ?? null) } });
  await plugin.act("tool:all");
  state.queue = [];
  ends.uv = failure("uv", "installer_exit_1", "curl: (6) could not resolve");
  ends.node = failure("node", "installer_exit_1");
  const page = await draw();
  const seen = texts(page);
  assert.ok(seen.includes("Couldn't install uv.") && seen.includes("Couldn't install Node.js."), seen.join("\n"));
  assert.ok(!seen.some((line) => line.includes("curl") || line.includes("installer_exit_1")));
  assert.ok(seen.includes("Try again"));
  assert.deepEqual(actions(page), ["tool:all", "skip:tools"]);
});

test("an install with no progress for twenty minutes says so and keeps being followed", async () => {
  const real = Date.now;
  let now = real();
  Date.now = () => now;
  try {
    const { plugin } = await open({ tools: bare });
    await plugin.act("tool:all");
    assert.ok(!texts((await kept(plugin)).page).some((line) => line.includes("longer than usual")));
    now += 21 * 60 * 1000;
    const late = await kept(plugin);
    assert.ok(texts(late.page).includes("uv is taking longer than usual, and it carries on if you skip this step."));
    assert.ok(late.kinds.includes("clock.Tick"));
  } finally {
    Date.now = real;
  }
});

test("the harness step moves on once the picked harness is installed", async () => {
  const ends = {};
  const { plugin, state, draw } = await open({ skipped: ["tools"], fixtures: { "installer.last": ({ id }) => ok(ends[id] ?? null) } });
  await draw();
  await plugin.act("install-picked", { "pick-claude-code": "true", "pick-codex": "false" });
  state.queue = [];
  const running = await kept(plugin);
  assert.ok(texts(running.page).includes("Installing now.") && running.kinds.includes("clock.Tick"));
  state.rows = [harness("claude-code", "Claude Code", "/bin/claude"), harness("codex", "Codex")];
  ends["claude-code"] = { ...failure("claude-code", null), ok: true };
  assert.ok(texts(await draw()).includes("Add an account"));
});

test("a failed harness install is one sentence with Try again and holds the step", async () => {
  const ends = {};
  const { plugin, state, draw } = await open({ skipped: ["tools"], fixtures: { "installer.last": ({ id }) => ok(ends[id] ?? null) } });
  await draw();
  await plugin.act("install-picked", { "pick-claude-code": "true", "pick-codex": "true" });
  state.queue = [];
  state.rows = [harness("claude-code", "Claude Code", "/bin/claude"), harness("codex", "Codex")];
  ends["claude-code"] = { ...failure("claude-code", null), ok: true };
  ends.codex = failure("codex", "installer_exit_1", "npm ERR! offline");
  const page = await draw();
  const seen = texts(page);
  assert.ok(seen.includes("Choose your harnesses") && seen.includes("Couldn't install Codex."), seen.join("\n"));
  assert.ok(!seen.some((line) => line.includes("npm ERR") || line.includes("installer_exit_1")));
  assert.ok(actions(page).includes("install:codex"));
});

test("with installs from the app off, the harness step waits for one installed by hand", async () => {
  const off = ok({ mode: "check_and_update", when: "on_button", online: "off", install: "off" });
  const { plugin } = await open({ skipped: ["tools"], fixtures: { "installer.settings": off } });
  const drawn = await kept(plugin);
  assert.ok(texts(drawn.page).includes("Install one yourself. This step moves on when CrazyAgent finds it."));
  assert.ok(drawn.kinds.includes("clock.Tick"));
});

test("a sign-in that finishes while the page is being drawn still ends the account step", async () => {
  const methods = [{ method: "subscription", label: "Sign in with Claude", url: "hidden", url_preset: null, key: "hidden", model: "hidden" }];
  const { plugin, state, draw } = await open({
    rows: [harness("claude-code", "Claude Code", "/bin/claude")],
    skipped: ["tools", "harnesses"],
    fixtures: {
      "model.catalog": ok({ providers: [{ provider: "claude", name: "Claude", methods }] }),
      "model.add": ok("1"),
      "harness.sign_in": ok({ state: "starting", url: "", code: "", wants_code: false, error: "" }),
      "harness.sign_in_status": () => {
        state.accounts = account(true);
        return ok({ state: "done", url: "", code: "", wants_code: false, error: "" });
      },
    },
  });
  for (const id of ["add-open", "add-pick:claude", "signin-start"]) {
    await draw();
    await plugin.act(id, { "account-name": "Mine" });
  }
  assert.deepEqual(actions(await draw()), []);
});

const TYPED = { name: "Ada", role: "Founder", bio: "", stack: "Rust, Go", detail: "detailed", initiative: "act_first" };

test("asks for the profile before the projects folder, and a saved one moves on", async () => {
  const { plugin, draw } = await open({ name: "", homeSet: false });
  const page = await draw();
  assert.ok(texts(page).includes("Tell CrazyAgent about you"));
  assert.deepEqual(actions(page), ["profile:save", "skip:profile"]);
  await plugin.act("profile:save", TYPED);
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.save_profile", { profile: {
    name: "Ada", role: "Founder", bio: "", preferred_stack: ["Rust", "Go"], detail: "detailed", initiative: "act_first",
  } }]);
  assert.ok(texts(await draw()).includes("Choose your projects folder"));
});

test("Skip for now keeps the profile step away", async () => {
  const { plugin, state, draw } = await open({ name: "" });
  await plugin.act("skip:profile");
  assert.deepEqual(state.skipped, ["profile"]);
  assert.ok(texts(await draw()).includes("Set up tools"));
});

test("a set-up install is not asked for a profile", async () => {
  const rows = [harness("claude-code", "Claude Code", "/bin/claude")];
  const { draw } = await open({ name: "", rows, accounts: account(true) });
  assert.deepEqual(actions(await draw()), []);
});
