import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { PLACES } from "../frontend/places.js";

const PROJECT = "shop-1";
const TARGET = { kind: "project", id: PROJECT };
const status = ok({
  state: "signed_in", login: "octo", method: "device", user_code: null, url: null, expires_ms: null, problem: null,
});
const defaults = ok([
  { rule: "squash_only", on: true }, { rule: "wiki_off", on: false }, { rule: "signed_commits", on: true },
]);
const rule = (name, on, state = "applied", message = null) => ({ rule: name, on, state, message });
const report = (over = {}) => ok({
  full_name: "octo/shop", is_private: true, checks: [], read_ms: "5", loading: false, problem: null,
  rules: [
    rule("squash_only", true),
    rule("signed_commits", false),
    rule("secret_scanning", false, "refused", "Advanced Security is not on"),
    rule("actions_outside_pr_approval", null, "not_applicable", "a private repository runs no outside pull request workflows"),
    rule("security_policy", null, "applied", null),
  ],
  ...over,
});

const base = {
  "github.status": status, "github.defaults": defaults, "github.save_defaults": ok(null),
  "github.rules": report(), "github.rules_load": ok(null), "github.set_rule": ok(null),
};
const open = async (page, target, fixtures = {}) => {
  const plugin = await loadPlugin("github-ui", { ...base, ...fixtures });
  const input = { page, ...(target === undefined ? {} : { target }) };
  return { plugin, drawn: () => plugin.render(input), ...await plugin.renderBoth(input) };
};
const words = (reply) => texts(reply.page).join("\n");
const switches = (reply) => reply.page.nodes.map((node) => node.component).filter((one) => one.kind === "switch");
const sent = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);

test("the rules of a repository are a section of the project's Settings", () => {
  const row = PLACES.find((one) => one.route === "project/settings-github" && one.plugin === "github-ui");
  assert.deepEqual([row.slot, row.page, row.label, row.target], ["main", "rules", "GitHub", "id"]);
});

test("Settings lists the rules for new repositories and saves each switch on its click", async () => {
  const { plugin, desktop, tui } = await open("account");
  for (const reply of [desktop, tui]) {
    assert.deepEqual(switches(reply).map((one) => [one.label, one.on]), [
      ["Squash merge only", true], ["Wiki off", false], ["Signed commits", true],
    ]);
  }
  const [, wiki] = switches(desktop);
  await plugin.act(wiki.change.id, { [wiki.id]: "true" });
  assert.deepEqual(sent(plugin, "github.save_defaults"), [{ rules: [{ rule: "wiki_off", on: true }] }]);
  await plugin.act("rules-standard");
  assert.deepEqual(sent(plugin, "github.save_defaults")[1], {
    rules: [{ rule: "squash_only", on: true }, { rule: "wiki_off", on: true }, { rule: "signed_commits", on: false }],
  });
});

test("a default that could not be saved is told in a sentence", async () => {
  const { plugin, drawn } = await open("account", undefined, { "github.save_defaults": refused("github_not_granted") });
  await plugin.act("rules-default:wiki_off", { "default.wiki_off": "true" });
  assert.match(words(await drawn()), /isn't allowed to do that/u);
});

test("a refused rule shows GitHub's text and its switch stays usable", async () => {
  const { plugin, desktop } = await open("rules", TARGET);
  assert.match(words(desktop), /octo\/shop, Private\./u);
  assert.match(words(desktop), /Advanced Security is not on/u);
  const scanning = switches(desktop).find((one) => one.label === "Secret scanning");
  assert.deepEqual([scanning.on, scanning.change.id], [false, `rules-set:${PROJECT}:secret_scanning`]);
  await plugin.act(scanning.change.id, { [scanning.id]: "true" });
  assert.deepEqual(sent(plugin, "github.set_rule"), [{ project: PROJECT, rule: "secret_scanning", on: true }]);
});

test("rules that cannot be switched are words, not switches", async () => {
  const { desktop } = await open("rules", TARGET);
  assert.deepEqual(switches(desktop).map((one) => one.label), ["Squash merge only", "Signed commits", "Secret scanning"]);
  assert.match(words(desktop), /Security policy \(SECURITY\.md\)/u);
  assert.match(words(desktop), /no outside pull request workflows/u);
});

test("rules never read are read by one press, and while a job runs no switch is offered", async () => {
  const unread = await open("rules", TARGET, { "github.rules": report({ rules: [], read_ms: null }) });
  assert.deepEqual(actions(unread.desktop.page), [`rules-load:${PROJECT}`]);
  await unread.plugin.act(`rules-load:${PROJECT}`);
  assert.deepEqual(sent(unread.plugin, "github.rules_load"), [{ project: PROJECT }]);
  const busy = await open("rules", TARGET, { "github.rules": report({ loading: true }) });
  assert.deepEqual(actions(busy.desktop.page), []);
  assert.equal(switches(busy.desktop).length, 0);
  assert.match(words(busy.desktop), /Working/u);
});

test("an unpublished project says where to publish it, and a declined change is no error", async () => {
  const none = await open("rules", TARGET, { "github.rules": report({ full_name: null, rules: [], read_ms: null }) });
  assert.match(words(none.desktop), /Publish this project from its Overview first/u);
  assert.deepEqual(actions(none.desktop.page), [`go:project:overview:${PROJECT}`]);
  const declined = await open("rules", TARGET, { "github.set_rule": refused("owner_declined") });
  await declined.plugin.act(`rules-set:${PROJECT}:squash_only`, { "rule.squash_only": "false" });
  assert.doesNotMatch(words(await declined.drawn()), /didn't/u);
  const failed = await open("rules", TARGET, { "github.set_rule": refused("github_rules_busy") });
  await failed.plugin.act(`rules-set:${PROJECT}:squash_only`, { "rule.squash_only": "false" });
  assert.match(words(await failed.drawn()), /still being changed/u);
});
