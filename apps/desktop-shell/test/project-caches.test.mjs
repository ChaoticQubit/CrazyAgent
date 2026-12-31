import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, texts } from "./fake-host.mjs";

const ACCESS = { page: "settings-access", target: { kind: "project", id: "p1" } };
const HEADING = "Tool caches in agent homes";
const HELP = {
  keep: "An agent keeps its .cache and npm cache from start to start, even when a run on another account or with less access filled them, so tools download less.",
  clear_when_raised: "An agent loses its .cache and npm cache when it starts with more access than a run that filled them, so nothing a narrower run left there reaches a wider one. What it left on another account waits until it runs on that account again.",
  clear_every_launch: "An agent loses its .cache and npm cache at every start; tools download what they need again.",
};
const FOLD = "A new choice counts from an agent's next start. If CrazyAgent stops unexpectedly, running agents lose these caches. Caches kept elsewhere, such as pip, Go and Homebrew, are cleared at every start.";

const SHARED = "Only agents with the same account, access settings, folders and tool servers share downloads, but one can change what another installs.";
const AGAIN = "When an agent's account, access settings, folders or tool servers change, its tools may download packages again.";
const OWN = "Full access runs agents without a sandbox, so their tools use their own caches.";

const choices = (extra = {}) => ok({
  access: "sandboxed", network: "open", levels: [{ id: "sandboxed", unavailable: "" }], toolchains: [],
  tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "",
  ...extra,
});

const access = async (policy, extra = {}) => {
  const plugin = loadPlugin("project-ui", {
    "project_policy.get": ok({ policy, read_paths: [], hidden_paths: [], version: "3" }),
    "project_policy.choices": choices(extra),
    "project_policy.save": ok("4"),
  });
  const loaded = await plugin;
  await loaded.render(ACCESS);
  return loaded;
};

const cards = (page) => page.nodes.filter((node) => node.component.action?.id.startsWith("home_caches:")).map((node) => {
  const inside = [];
  const walk = (at) => {
    inside.push(page.nodes[at].component);
    (page.nodes[at].children ?? []).forEach(walk);
  };
  (node.children ?? []).forEach(walk);
  return {
    id: node.component.action.id.slice("home_caches:".length),
    lines: inside.filter((each) => each.kind === "text").map((each) => each.text),
    on: inside.some((each) => each.kind === "status_chip"),
  };
});

const saved = (plugin) => plugin.calls.filter(([capability]) => capability === "project_policy.save").map(([, input]) => JSON.parse(input.policy));

test("the three choices are drawn with the help of the picked one only", async () => {
  const plugin = await access("{}");
  const { desktop, tui } = await plugin.renderBoth(ACCESS);
  for (const { page } of [desktop, tui]) {
    assert.ok(texts(page).includes(HEADING));
    assert.deepEqual(cards(page), [
      { id: "keep", lines: ["Keep"], on: false },
      { id: "clear_when_raised", lines: ["Clear when access is raised", HELP.clear_when_raised], on: true },
      { id: "clear_every_launch", lines: ["Clear every launch"], on: false },
    ]);
    assert.ok(texts(page).includes(FOLD));
  }
});

test("picking a choice saves home_caches and keeps every other stored field, unknown ones too", async () => {
  const plugin = await access('{"access":"sandboxed","ide_git_hooks":true,"later_setting":{"a":1}}');
  await plugin.act("home_caches:keep");
  const { page } = await plugin.render(ACCESS);
  assert.ok(actions(page).includes("access-save"));
  assert.equal(cards(page).find((each) => each.on).lines[1], HELP.keep);
  await plugin.act("access-save");
  assert.deepEqual(saved(plugin), [{ access: "sandboxed", ide_git_hooks: true, later_setting: { a: 1 }, network: "open", toolchains: [], home_caches: "keep" }]);
});

test("a save of something else writes no cache choice the policy did not hold", async () => {
  const plugin = await access('{"access":"sandboxed"}');
  await plugin.act("network:none");
  await plugin.act("access-save");
  assert.deepEqual(saved(plugin), [{ access: "sandboxed", network: "none", toolchains: [] }]);
});

test("a choice the page does not offer is not taken", async () => {
  const plugin = await access("{}");
  await plugin.act("home_caches:forever");
  assert.ok(!actions((await plugin.render(ACCESS)).page).includes("access-save"));
});

test("a computer that keeps no caches says so and offers no choice", async () => {
  const why = "Only macOS keeps these caches here. On this computer an agent starts with empty ones.";
  const plugin = await access("{}", { home_caches_unavailable: why });
  await plugin.act("home_caches:keep");
  const { page } = await plugin.render(ACCESS);
  assert.ok(texts(page).includes(HEADING) && texts(page).includes(why));
  assert.deepEqual(cards(page), []);
  assert.ok(!actions(page).includes("access-save"));
});

test("the uv and pnpm cache says who shares it and when packages download again", async () => {
  const plugin = await access("{}");
  const { desktop, tui } = await plugin.renderBoth(ACCESS);
  for (const { page } of [desktop, tui]) {
    assert.ok(texts(page).includes(SHARED) && texts(page).includes(AGAIN));
    assert.ok(!texts(page).includes(OWN));
  }
  const full = await access("{}", { access: "full", levels: [{ id: "full", unavailable: "" }] });
  const { page } = await full.render(ACCESS);
  assert.ok(texts(page).includes(OWN) && !texts(page).includes(AGAIN));
});
