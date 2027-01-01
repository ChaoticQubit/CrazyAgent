import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { PLACES } from "../frontend/places.js";

const status = (over = {}) => ok({
  state: "signed_out", login: null, method: null, user_code: null, url: null, expires_ms: null, problem: null, ...over,
});
const waiting = (over = {}) => status({
  state: "waiting", user_code: "WDJB-MJHT", url: "https://github.com/login/device", expires_ms: "1", ...over,
});

const open = async (reply, more = {}) => {
  const plugin = await loadPlugin("github-ui", { "github.status": reply, "github.defaults": ok([]), ...more });
  const drawn = await plugin.renderBoth({ page: "account" });
  return { plugin, ...drawn };
};

const words = (reply) => texts(reply.page).join("\n");
const shown = async (plugin) => words(await plugin.render({ page: "account" }));
const components = (reply) => reply.page.nodes.map((node) => node.component);

test("the page is placed in Settings and follows GitHub's events", async () => {
  const row = PLACES.find((entry) => entry.route === "settings/github");
  assert.equal(row.plugin, "github-ui");
  const { desktop, tui } = await open(status());
  assert.deepEqual(desktop.kinds, ["github.GithubChanged"]);
  assert.deepEqual(tui.kinds, ["github.GithubChanged"]);
  const manifest = readFileSync(new URL("../../../plugins/t3/github-ui/plugin.toml", import.meta.url), "utf8");
  assert.match(manifest, /^permissions = \["github\.account", "github\.clone", "github\.events", "github\.publish", "github\.read", "projects\.read"\]$/mu);
});

test("signed out offers one press to sign in and one to paste, and no field", async () => {
  const { plugin, desktop } = await open(status(), { "github.sign_in": ok(null), "github.save_token": ok(null) });
  assert.deepEqual(actions(desktop.page), ["sign-in", "save-token"]);
  assert.ok(!components(desktop).some((part) => part.kind === "field" || part.kind === "form"));
  await plugin.act("sign-in");
  assert.deepEqual(plugin.calls.at(-1), ["github.sign_in", {}]);
  await plugin.act("save-token");
  assert.deepEqual(plugin.calls.at(-1), ["github.save_token", {}]);
});

test("every step of signing in stands in one card, under what went wrong", async () => {
  const states = [{}, { state: "starting" }, waiting().ok, { state: "signed_in", login: "octocat", method: "device" }, { problem: "github_code_expired" }];
  for (const state of states) {
    const { desktop: { page } } = await open(status(state));
    const [root] = page.nodes;
    const inside = (at) => [at, ...(page.nodes[at].children ?? []).flatMap(inside)];
    const top = root.children.map((at) => page.nodes[at].component.kind);
    assert.deepEqual(top, state.problem ? ["heading", "notice", "card"] : ["heading", "card"], JSON.stringify(state));
    const card = inside(root.children.at(-1)).map((at) => page.nodes[at].component);
    assert.equal(card.filter((part) => part.kind === "button").length, actions(page).length);
    assert.ok(card.some((part) => part.kind === "heading" && part.text === "Your account"));
  }
});

test("starting and checking say what is happening and can be cancelled", async () => {
  for (const [state, said] of [["starting", "Asking GitHub for a code"], ["checking", "Checking the sign-in with GitHub"]]) {
    const { plugin, desktop } = await open(status({ state }), { "github.cancel_sign_in": ok(null) });
    assert.ok(words(desktop).includes(said), state);
    assert.deepEqual(actions(desktop.page), ["cancel-sign-in"]);
    await plugin.act("cancel-sign-in");
    assert.deepEqual(plugin.calls.at(-1), ["github.cancel_sign_in", {}]);
  }
});

test("waiting shows the code large with a copy action and no button that says it is done", async () => {
  const { plugin, desktop, tui } = await open(waiting(), { "github.cancel_sign_in": ok(null) });
  assert.deepEqual(actions(tui.page), ["cancel-sign-in"], "the terminal app has no clipboard action");
  assert.ok(components(desktop).some((part) => part.kind === "markdown" && part.text === "# WDJB-MJHT"));
  assert.deepEqual(actions(desktop.page), ["copy:WDJB-MJHT", "cancel-sign-in"]);
  assert.ok(words(desktop).includes("https://github.com/login/device"));
  assert.ok(words(desktop).includes("Waiting for you to approve on GitHub"));
  assert.ok(!/refresh|i have done|i've done/iu.test(words(desktop)));
  await plugin.act("copy:WDJB-MJHT");
  assert.ok((await shown(plugin)).includes("Code copied."));
  assert.deepEqual(plugin.calls.filter(([name]) => name !== "github.status"), []);
});

test("a code or address that is not GitHub's shape is never markup, a copy action or a link", async () => {
  const { desktop } = await open(waiting({ user_code: "![x](https://evil)", url: "https://github.com.evil.example/" }));
  assert.ok(!components(desktop).some((part) => part.kind === "markdown"));
  assert.deepEqual(actions(desktop.page), ["cancel-sign-in"]);
  assert.ok(!words(desktop).includes("evil.example"));
});

test("signed in names the account and how it signed in, and signs out", async () => {
  for (const [method, said] of [["device", "with a code"], ["token", "with a pasted token"], ["cli", "GitHub CLI"]]) {
    const { plugin, desktop } = await open(status({ state: "signed_in", login: "octocat", method }), { "github.sign_out": ok(null) });
    assert.ok(words(desktop).includes("Signed in as octocat"));
    assert.ok(words(desktop).includes(said), method);
    assert.deepEqual(actions(desktop.page), ["clone-open", "sign-out"]);
    await plugin.act("sign-out");
    assert.deepEqual(plugin.calls.at(-1), ["github.sign_out", {}]);
  }
});

test("a login is data: no markup, no direction marks, bounded, in no action", async () => {
  const login = `<img src=x>\u202e**b**${"a".repeat(300)}`;
  const { desktop } = await open(status({ state: "signed_in", login, method: "device" }));
  const drawn = words(desktop);
  assert.ok(!drawn.includes("\u202e"));
  assert.ok(!components(desktop).some((part) => part.kind === "markdown"));
  assert.ok([...drawn.split("\n").find((line) => line.startsWith("Signed in as"))].length <= 270);
  assert.deepEqual(actions(desktop.page), ["clone-open", "sign-out"]);
});

test("Linux says sign-in is off and offers no button", async () => {
  const { desktop, tui } = await open(status({ problem: "github_sign_in_unavailable" }));
  assert.ok(words(desktop).includes("off on Linux"));
  assert.deepEqual(actions(desktop.page), []);
  assert.deepEqual(actions(tui.page), []);
});

const PROBLEMS = [
  "github_sign_in_expired", "github_sign_in_denied", "github_device_flow_refused", "github_client_id_refused",
  "github_reply_invalid", "github_sign_in_lost", "github_token_refused", "github_token_unsaved",
  "github_token_not_deleted", "github_not_granted", "github_unreachable", "github_sign_in_pending",
  "github_sign_in_slow_down", "curl_missing", "something_new",
];

test("every problem is a sentence that says what to do, never a code", async () => {
  const seen = new Set();
  for (const problem of PROBLEMS) {
    const { desktop } = await open(status({ problem }));
    const notice = components(desktop).find((part) => part.kind === "notice");
    assert.ok(notice.text.length > 30 && notice.text.endsWith("."), problem);
    assert.ok(!notice.text.includes("_"), problem);
    assert.deepEqual(actions(desktop.page), ["sign-in", "save-token"]);
    seen.add(notice.text);
  }
  assert.ok(seen.size >= 12);
});

test("a computer without curl is told to install it", async () => {
  const { desktop } = await open(status({ problem: "curl_missing" }));
  const notice = components(desktop).find((part) => part.kind === "notice");
  assert.equal(notice.text, "CrazyAgent needs curl and this computer doesn't have it, so install curl and try again.");
});

test("a refused press is explained, and an unread status draws no button", async () => {
  for (const code of ["github_sign_in_busy", "github_already_signed_in", "secret_owner_entry_missing", "odd_code"]) {
    const { plugin } = await open(status(), { "github.save_token": refused(code) });
    await plugin.act("save-token");
    const after = await plugin.render({ page: "account" });
    const notice = components(after).find((part) => part.kind === "notice");
    assert.ok(notice.text.endsWith(".") && !notice.text.includes("_"), code);
  }
  const { desktop } = await open(refused("offline"));
  assert.ok(components(desktop).some((part) => part.kind === "load_error"));
  assert.deepEqual(actions(desktop.page), []);
});
