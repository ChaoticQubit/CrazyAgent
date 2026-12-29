import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const entry = (method, label, url, key, model, url_preset = null) => ({ method, label, url, url_preset, key, model });
const keyed = entry("api_key", "Use an API key", "hidden", "required", "required", "https://api.openai.com/v1");
const CATALOG = ok({ providers: [
  { provider: "chatgpt", name: "ChatGPT", methods: [entry("subscription", "Sign in with ChatGPT", "hidden", "hidden", "hidden"), keyed] },
  { provider: "openai_api", name: "OpenAI API", methods: [keyed] },
  { provider: "openai_compatible", name: "OpenAI-compatible URL", methods: [entry("url", "Connect a URL", "required", "optional", "required")] },
  { provider: "local", name: "Local models (Ollama)", methods: [entry("url", "Connect a URL", "required", "hidden", "required", "http://127.0.0.1:11434/v1")] },
] });

const account = (id, label, more = {}) => ({ id, provider: "openai_api", label, limited: false, five_hour: null, weekly: null, signed_in: false, ...more });
const profile = (id, more = {}) => ({
  account: id, provider: "openai_api", provider_name: "OpenAI API", method: "api_key", method_label: "Use an API key",
  name: "x", url: "https://api.openai.com/v1", model: "gpt", keyed: true, signed_in: false, ...more,
});
const pool = (id, name, members) => ({ id, name, members, projects: ["p1"], strategy: "balanced", fallback_allowed: true });

const page = (items, more = false) => ok({ items, more });
const fixtures = (extra = {}) => ({
  "model.accounts": page([account("1", "Work\u202e key"), account("2", "Home", { provider: "local", signed_in: true })]),
  "model.profile": ({ account: id }) => ok(id === "1" ? profile(id) : profile(id, {
    provider: "local", provider_name: "Local models (Ollama)", method: "url", method_label: "Connect a URL",
    url: "http://127.0.0.1:11434/v1", keyed: false, signed_in: true,
  })),
  "model.pools": ok({ pools: [pool("a", "Main", ["1"])] }),
  "model.catalog": CATALOG,
  ...extra,
});

const open = (extra) => loadPlugin("models-ui", fixtures(extra));
const closing = (page, kind) => page.nodes.find((node) => node.component.kind === kind)?.component.close;
const shown = async (plugin) => texts((await plugin.render({ page: "accounts" })).page);
const ids = async (plugin) => actions((await plugin.render({ page: "accounts" })).page);
const last = (plugin, name) => plugin.calls.filter(([capability]) => capability === name).at(-1)?.[1];
const writes = (plugin) => plugin.calls.map(([name]) => name)
  .filter((name) => !["model.accounts", "model.profile", "model.pools", "model.catalog"].includes(name));

test("the list names each account with its provider, status and pool count, controls removed", async () => {
  const plugin = await open();
  const reply = await plugin.renderBoth({ page: "accounts" });
  for (const { page } of [reply.desktop, reply.tui]) {
    const rows = page.nodes.filter((node) => node.component.kind === "list_row").map((node) => [
      node.component.action.id, ...node.children.map((at) => page.nodes[at].component).map((each) => (each.kind === "status_chip" ? [each.text, each.tone] : each.text)),
    ]);
    assert.deepEqual(rows, [
      ["open:1", "Work  key", "OpenAI API. Sign-in method: Use an API key. In 1 pool.", ["Key saved", "success"]],
      ["open:2", "Home", "Local models (Ollama). Sign-in method: Connect a URL. Not in a pool.", ["Signed in", "success"]],
    ]);
  }
  assert.ok(texts(reply.tui.page).includes("2 accounts"));
  assert.deepEqual(writes(plugin), []);
});

test("no accounts shows the empty state and a refused read shows retry", async () => {
  const empty = await open({ "model.accounts": page([]) });
  assert.ok((await shown(empty)).includes("No accounts yet"));
  const broken = await open({ "model.accounts": refused() });
  assert.ok((await shown(broken)).includes("Couldn't load accounts."));
  assert.deepEqual(await ids(broken), ["retry"]);
});

test("a refused pools read keeps the accounts", async () => {
  const plugin = await open({ "model.pools": refused() });
  assert.ok((await ids(plugin)).includes("open:1"));
  assert.ok((await shown(plugin)).includes("OpenAI API. Sign-in method: Use an API key."));
});

test("a limited or signed out account's chip warns, and one that only holds a URL stays plain", async () => {
  const chip = async (more, set) => {
    const plugin = await open({ "model.accounts": page([account("1", "A", more)]), "model.profile": ok(profile("1", set)) });
    const { nodes } = (await plugin.render({ page: "accounts" })).page;
    const found = nodes.find((node) => node.component.kind === "status_chip").component;
    return [found.text, found.tone];
  };
  assert.deepEqual(await chip({ limited: true, signed_in: true }, {}), ["At a limit", "warning"]);
  assert.deepEqual(await chip({}, { method: "subscription", keyed: false }), ["Not signed in", "warning"]);
  assert.deepEqual(await chip({}, { method: "url", keyed: false }), ["Saved", "muted"]);
});

test("search, provider and the button are one row, and a picked provider filters at once", async () => {
  const plugin = await open();
  const { page: drawn } = await plugin.render({ page: "accounts" });
  const form = drawn.nodes.find((node) => node.component.id === "filter-accounts");
  assert.deepEqual([form.component.label, form.component.submit.inputs], ["Search", ["account-search", "account-provider"]]);
  assert.equal(form.children.length, 1);
  assert.deepEqual(drawn.nodes[form.children[0]].children.map((at) => drawn.nodes[at].component.id), ["account-search", "account-provider"]);
  await plugin.act("filter", { "account-search": "home", "account-provider": "all" });
  await plugin.act("filter-provider", { "account-provider": "openai_api" });
  assert.ok((await shown(plugin)).includes("No accounts match."), "the search stays");
  await plugin.act("filter-provider", { "account-provider": "all" });
  assert.ok((await shown(plugin)).includes("1 of 2 accounts"));
});

test("search and provider narrow the list", async () => {
  const plugin = await open();
  await plugin.act("filter", { "account-search": "home", "account-provider": "all" });
  assert.ok((await shown(plugin)).includes("1 of 2 accounts"));
  await plugin.act("filter", { "account-search": "zzz", "account-provider": "all" });
  assert.ok((await shown(plugin)).includes("No accounts match."));
  await plugin.act("clear");
  assert.ok((await shown(plugin)).includes("2 accounts"));
});

test("rename sends the account and the typed name", async () => {
  const plugin = await open({ "model.rename": ok(null) });
  await plugin.act("open:1");
  await plugin.render({ page: "accounts" });
  await plugin.act("rename", { "rename-1": " Team " });
  assert.deepEqual(last(plugin, "model.rename"), { account: "1", name: "Team" });
  assert.ok((await shown(plugin)).includes("Account renamed."));
});

test("delete asks first, names the pools, and removes only on yes", async () => {
  const plugin = await open({ "model.remove": ok(null) });
  await plugin.act("open:1");
  await plugin.act("delete");
  const asked = await shown(plugin);
  assert.ok(asked.includes("It leaves pool Main. Main has no other account."));
  assert.ok(asked.includes("Remove from pools and delete"));
  assert.equal(closing((await plugin.render({ page: "accounts" })).page, "dialog"), "delete-no");
  await plugin.act("delete-no");
  assert.equal(closing((await plugin.render({ page: "accounts" })).page, "drawer"), "close");
  await plugin.act("delete-yes");
  assert.equal(last(plugin, "model.remove"), undefined);
  await plugin.act("delete");
  await plugin.act("delete-yes");
  assert.deepEqual(last(plugin, "model.remove"), { account: "1" });
});

test("check runs only on a press and says what the server answered", async () => {
  const plugin = await open({ "model.check": ok({ reachable: true, accepted: true, status: 200, models: ["a", "b"] }) });
  await plugin.act("open:2");
  await shown(plugin);
  assert.equal(last(plugin, "model.check"), undefined);
  await plugin.act("check");
  assert.ok((await shown(plugin)).includes("Connected. 2 models found."));
});

test("adding a key account shows no key field and asks the kernel for the key", async () => {
  const plugin = await open({ "model.add": ok("3") });
  await plugin.act("add-open");
  assert.deepEqual((await ids(plugin)).filter((id) => id.startsWith("add-pick:")),
    ["add-pick:chatgpt", "add-pick:openai_api", "add-pick:openai_compatible", "add-pick:local"]);
  await plugin.act("add-pick:openai_api");
  const form = (await plugin.render({ page: "accounts" })).page.nodes.map((node) => node.component);
  assert.deepEqual(form.filter((each) => each.kind === "field").map((each) => each.id), ["account-name", "account-model"]);
  assert.equal(form.find((each) => each.id === "account-name").value, "OpenAI API 1");
  await plugin.act("add-save", { "account-name": "Work", "account-model": "gpt-5" });
  assert.deepEqual(last(plugin, "model.add"), { draft: {
    provider: "openai_api", method: "api_key", name: "Work", url: null, model: "gpt-5", with_key: true,
  } });
  assert.ok((await shown(plugin)).includes("Key saved. CrazyAgent will check it the first time an agent uses it."));
});

test("a bad draft sends nothing and a refused add keeps what was typed", async () => {
  const plugin = await open({ "model.add": refused("account_url_invalid") });
  await plugin.act("add-open");
  await plugin.act("add-pick:openai_compatible");
  await plugin.act("add-save", { "account-name": "A", "account-url": "https://x/v1", "account-model": "two words" });
  assert.ok((await shown(plugin)).includes("Use a model name without spaces."));
  assert.equal(last(plugin, "model.add"), undefined);
  await plugin.act("add-save", { "account-name": "A", "account-url": "nope", "account-model": "m", "account-keyed": "true" });
  assert.equal(last(plugin, "model.add").draft.with_key, true);
  const form = (await plugin.render({ page: "accounts" })).page.nodes.map((node) => node.component);
  assert.equal(form.find((each) => each.id === "account-url").value, "nope");
});

test("find models offers the local server's list and a URL account is checked after saving", async () => {
  const plugin = await open({
    "model.local_models": ok({ models: ["llama", "qwen", "llama"] }),
    "model.add": ok("3"),
    "model.check": ok({ reachable: false, accepted: false, status: 0, models: [] }),
  });
  await plugin.act("add-open");
  await plugin.act("add-pick:local");
  await plugin.act("add-find", { "account-name": "Box", "account-url": "http://127.0.0.1:11434/v1", "account-model": "" });
  const form = (await plugin.render({ page: "accounts" })).page.nodes.map((node) => node.component);
  assert.deepEqual(form.find((each) => each.id === "account-model").choices.map((choice) => choice.value), ["m0", "m1"]);
  assert.deepEqual(form.find((each) => each.id === "account-model").choices.map((choice) => choice.label), ["llama", "qwen"]);
  assert.equal(form.find((each) => each.id === "account-name").value, "Box");
  await plugin.act("add-save", { "account-name": "Box", "account-url": "http://127.0.0.1:11434/v1", "account-model": "m1" });
  assert.equal(last(plugin, "model.add").draft.model, "qwen");
  assert.equal(last(plugin, "model.add").draft.with_key, false);
  assert.ok((await shown(plugin)).includes("Saved. Can't reach this URL. Check the address and that the server is running."));
});

test("a full page of 64 accounts draws and offers more", async () => {
  const plugin = await open({
    "model.accounts": ({ after }) => {
      const from = after === null ? 0 : Number(after);
      return page(Array.from({ length: 32 }, (_, at) => account(String(from + at + 1), `n${from + at}`)), true);
    },
    "model.profile": ({ account: id }) => ok(profile(id)),
  });
  assert.ok((await ids(plugin)).includes("more:64"));
  await plugin.act("more:64");
  assert.ok((await ids(plugin)).includes("first"));
});
