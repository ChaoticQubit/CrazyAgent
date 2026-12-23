import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const URL_CODEX = "https://auth.openai.com/device";
const URL_CLAUDE = `https://claude.com/cai/oauth/authorize?code=true&state=${"s".repeat(600)}`;
const view = (state, more = {}) => ok({ state, url: "", code: "", wants_code: false, error: "", ...more });
const account = (signed_in, provider = "claude") => ({ id: "1", provider, label: "Mine", limited: false, signed_in });
const profile = (provider = "claude") => ok({
  account: "1", provider, provider_name: "Claude", method: "subscription", method_label: "Sign in",
  name: "Mine", url: null, model: "native-default", keyed: false, signed_in: false,
});
const CATALOG = ok({ providers: [{ provider: "chatgpt", name: "ChatGPT", methods: [
  { method: "subscription", label: "Sign in with ChatGPT", url: "hidden", url_preset: null, key: "hidden", model: "hidden" },
] }] });

const fixtures = (extra = {}, signed_in = false, provider = "claude") => ({
  "model.accounts": ok({ items: [account(signed_in, provider)], more: false }),
  "model.profile": profile(provider),
  "model.pools": ok({ pools: [] }),
  "model.catalog": CATALOG,
  "model.add": ok("1"),
  "model.remove": ok(null),
  "harness.list": ok([
    { id: "claude-code", name: "Claude Code", path: "/bin/claude", version: null, chosen: false },
    { id: "codex", name: "Codex", path: "/bin/codex", version: null, chosen: false },
  ]),
  "harness.sign_in": view("starting"),
  "harness.sign_in_status": view("waiting", { url: URL_CLAUDE, wants_code: true }),
  "harness.sign_in_code": ok(null),
  "harness.sign_in_cancel": ok(null),
  "harness.sign_out": ok(null),
  ...extra,
});

const open = (...args) => loadPlugin("models-ui", fixtures(...args));
const draw = async (plugin) => (await plugin.renderBoth({ page: "accounts" })).desktop.page;
const shown = async (plugin) => texts(await draw(plugin));
const ids = async (plugin) => actions(await draw(plugin));
const called = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).map(([, input]) => input);

test("a signed-out account signs in from its drawer and never draws the code back", async () => {
  const plugin = await open();
  await plugin.act("open:1");
  assert.ok((await ids(plugin)).includes("signin-open"));
  assert.ok(!(await ids(plugin)).includes("signin-out"));
  await plugin.act("signin-open");
  assert.deepEqual(called(plugin, "harness.sign_in"), []);
  await plugin.act("signin-start");
  assert.deepEqual(called(plugin, "harness.sign_in"), [{ harness: "claude-code", account: "1", device_code: false }]);
  const waiting = await draw(plugin);
  assert.ok(texts(waiting).includes(URL_CLAUDE), "the whole link is drawn");
  assert.ok(actions(waiting).includes("signin-cancel"));
  await plugin.act("signin-send", { "signin-code": " secret#code " });
  assert.deepEqual(called(plugin, "harness.sign_in_code"), [{ harness: "claude-code", account: "1", code: "secret#code" }]);
  const after = JSON.stringify(await draw(plugin));
  assert.ok(!after.includes("secret#code"));
  assert.ok(after.includes("Code sent."));
});

test("a refused code is not repeated in the message", async () => {
  const plugin = await open({ "harness.sign_in_code": refused("agents_sign_in_code_invalid") });
  await plugin.act("open:1");
  await plugin.act("signin-open");
  await plugin.act("signin-start");
  await plugin.act("signin-send", { "signin-code": "secret#code" });
  const page = JSON.stringify(await draw(plugin));
  assert.ok(page.includes("Paste the code exactly as Claude shows it."));
  assert.ok(!page.includes("secret#code"));
});

test("ChatGPT offers a device code first, and failed and done show", async () => {
  let state = view("waiting", { url: URL_CODEX, code: "AB12-CD34" });
  const plugin = await open({ "harness.sign_in_status": () => state }, false, "chatgpt");
  await plugin.act("open:1");
  await plugin.act("signin-open");
  assert.deepEqual((await ids(plugin)).filter((id) => id.startsWith("signin-")), ["signin-start", "signin-browser"]);
  await plugin.act("signin-start");
  assert.equal(called(plugin, "harness.sign_in")[0].device_code, true);
  assert.ok((await shown(plugin)).includes("AB12-CD34"));
  state = view("failed", { error: "agents_sign_in_failed" });
  assert.ok((await shown(plugin)).includes("Sign-in didn't finish."));
  state = view("signed_in");
  assert.ok((await shown(plugin)).includes("Signed in."));
  await plugin.act("signin-done");
  assert.ok((await ids(plugin)).includes("signin-open"));
});

test("cancel and closing the drawer stop an open sign-in", async () => {
  const plugin = await open();
  await plugin.act("open:1");
  await plugin.act("signin-open");
  await plugin.act("signin-start");
  await plugin.act("signin-cancel");
  assert.equal(called(plugin, "harness.sign_in_cancel").length, 1);
  await plugin.act("signin-open");
  await plugin.act("signin-start");
  await plugin.act("close");
  assert.equal(called(plugin, "harness.sign_in_cancel").length, 2);
});

test("a signed-in account signs out, and is signed out before it is deleted", async () => {
  const plugin = await open({}, true);
  await plugin.act("open:1");
  await plugin.act("signin-out");
  assert.deepEqual(called(plugin, "harness.sign_out"), [{ harness: "claude-code", account: "1" }]);
  await plugin.act("delete");
  await plugin.act("delete-yes");
  assert.equal(called(plugin, "harness.sign_out").length, 2);
  assert.equal(called(plugin, "model.remove").length, 1);
});

test("an account whose sign-out is refused is not deleted", async () => {
  const plugin = await open({ "harness.sign_out": refused("capability_needs_owner") }, true);
  await plugin.act("open:1");
  await plugin.act("delete");
  await plugin.act("delete-yes");
  assert.deepEqual(called(plugin, "model.remove"), []);
  assert.ok((await shown(plugin)).includes("Not confirmed, so nothing changed."));
});

test("adding a subscription opens its sign-in, and leaving it removes the account", async () => {
  const plugin = await open();
  await plugin.act("add-open");
  await plugin.act("add-pick:chatgpt");
  await plugin.act("add-save", { "account-name": "Mine" });
  assert.equal(called(plugin, "model.add")[0].draft.method, "subscription");
  assert.ok((await ids(plugin)).includes("signin-start"));
  await plugin.act("signin-start");
  await plugin.act("add-close");
  assert.equal(called(plugin, "harness.sign_in_cancel").length, 1);
  assert.deepEqual(called(plugin, "model.remove"), [{ account: "1" }]);
});

test("leaving a finished sign-in keeps the account", async () => {
  const plugin = await open({ "harness.sign_in_status": view("signed_in") });
  await plugin.act("add-open");
  await plugin.act("add-pick:chatgpt");
  await plugin.act("add-save", { "account-name": "Mine" });
  await plugin.act("signin-start");
  assert.ok(!(await ids(plugin)).includes("add-close"), "a signed-in account offers no stop");
  await plugin.act("add-close");
  assert.deepEqual(called(plugin, "model.remove"), []);
});

test("Get ready for agents names each blocker with the page that fixes it", async () => {
  const missing = ok([{ id: "claude-code", name: "Claude Code", path: null, version: null, chosen: false }]);
  const plugin = await open({ "harness.list": missing });
  await plugin.act("open:1");
  const page = await draw(plugin);
  const words = texts(page);
  for (const each of ["Get ready for agents", "Claude Code isn't installed.", "It isn't signed in.",
    "No project uses a pool with this account."]) assert.ok(words.includes(each), each);
  for (const id of ["go:settings:harnesses", "signin-open", "go:settings:pools"]) {
    assert.equal(actions(page).filter((each) => each === id).length, 1, id);
  }
});

test("a signed-in account in a project's pool is ready, and a key account never is", async () => {
  const pools = ok({ pools: [{ id: "a", name: "A", members: ["1"], projects: ["p"], strategy: null, fallback_allowed: false }] });
  const ready = await open({ "model.pools": pools }, true);
  await ready.act("open:1");
  assert.ok((await shown(ready)).includes("Ready for agents."));
  const key = ok({ ...profile().ok, method: "api_key", keyed: true });
  const keyed = await open({ "model.pools": pools, "model.profile": key }, true);
  await keyed.act("open:1");
  const words = await shown(keyed);
  assert.ok(words.includes("Agents run only on a ChatGPT or Claude sign-in for now."));
  assert.ok(!words.includes("Ready for agents."));
});
