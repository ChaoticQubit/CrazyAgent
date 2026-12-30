import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";
import { PLACES } from "../frontend/places.js";

const status = (state = "signed_in") => ok({
  state, login: state === "signed_in" ? "octo" : null, method: state === "signed_in" ? "device" : null,
  user_code: null, url: null, expires_ms: null, problem: null,
});
const repo = (full_name, over = {}) => ({ full_name, is_private: false, refused: null, ...over });
const page = (items, over = {}) => ({ items, more: false, read_ms: String(Date.now()), loading: false, problem: null, ...over });
const unread = (over = {}) => ok({ items: [], more: false, read_ms: null, loading: false, problem: null, ...over });
const pages = (...stored) => (input) => (input.page <= stored.length ? ok(stored[input.page - 1]) : unread());
const clone = (state = "idle", over = {}) => ok({ state, full_name: null, folder: null, code: null, ...over });

const open = async (fixtures = {}) => {
  const plugin = await loadPlugin("github-ui", {
    "github.status": status(), "github.repos": pages(page([repo("octo/site")])), "github.clone_status": clone(), "github.defaults": ok([]),
    "github.repos_load": ok(null), "github.clone": ok(null), ...fixtures,
  });
  const drawn = () => plugin.render({ page: "clone" });
  return { plugin, drawn, ...await plugin.renderBoth({ page: "clone" }) };
};
const words = (reply) => texts(reply.page).join("\n");
const components = (reply) => reply.page.nodes.map((node) => node.component);
const loads = (plugin) => plugin.calls.filter(([name]) => name === "github.repos_load").map(([, input]) => input.page);

test("the page has its own address, is followed by GitHub's events and offers the way home", async () => {
  const row = PLACES.find((entry) => entry.route === "clone");
  assert.deepEqual([row.plugin, row.page, row.slot], ["github-ui", "clone", "main"]);
  const { desktop, tui } = await open();
  assert.deepEqual(desktop.kinds, ["github.GithubChanged"]);
  assert.deepEqual(tui.kinds, ["github.GithubChanged"]);
  assert.ok(actions(desktop.page).includes("go:home"));
  assert.ok(words(desktop).includes("Clone from GitHub"));
});

test("not signed in leads to the GitHub settings page and reads nothing", async () => {
  for (const state of ["signed_out", "waiting"]) {
    const { plugin, desktop } = await open({ "github.status": status(state) });
    assert.ok(words(desktop).includes("Sign in to GitHub to see your repositories."), state);
    assert.ok(actions(desktop.page).includes("go:settings:github"), state);
    assert.ok(!plugin.calls.some(([name]) => name === "github.repos"), state);
  }
});

test("a list being read says so and offers no load, and a read one says when with one press to reload", async () => {
  const first = await open({ "github.repos": () => unread({ loading: true }) });
  assert.ok(words(first.desktop).includes("Loading your repositories from GitHub..."));
  assert.ok(!actions(first.desktop.page).includes("reload"));

  const read = await open({ "github.repos": pages(page([repo("octo/site")], { read_ms: String(Date.now() - 5 * 60_000) })) });
  assert.ok(words(read.desktop).includes("Read 5 min ago."));
  await read.plugin.act("reload");
  assert.deepEqual(loads(read.plugin), [1]);

  const again = await open({ "github.repos": pages(page([repo("octo/site")], { loading: true })) });
  assert.ok(words(again.desktop).includes("Loading your repositories from GitHub..."));
  assert.ok(words(again.desktop).includes("octo/site"), "the list as last read stays up");

  const reloading = await open({ "github.repos": pages(page([repo("octo/site")], { more: true, loading: true })) });
  assert.ok(!actions(reloading.desktop.page).some((id) => id.startsWith("load:")), "another page would replace the reload");
});

test("an address opened before anything was read offers one press to load", async () => {
  const { plugin, desktop } = await open({ "github.repos": () => unread() });
  assert.deepEqual(actions(desktop.page).filter((id) => id === "reload"), ["reload"]);
  assert.ok(words(desktop).includes("Load your repositories"));
  await plugin.act("reload");
  assert.deepEqual(loads(plugin), [1]);
});

test("a row is text, marks a private one, says why one cannot be cloned and offers Clone for the rest", async () => {
  const long = `octo/${"n".repeat(100)}`;
  const { desktop } = await open({
    "github.repos": pages(page([
      repo("octo/site", { is_private: true }),
      repo("octo/<img src=x>", { refused: "github_repo_name_unsupported" }),
      repo("octo/huge", { refused: "github_clone_too_large" }),
      repo(long),
    ])),
  });
  assert.ok(components(desktop).every((part) => part.kind !== "markdown"));
  assert.ok(words(desktop).includes("octo/<img src=x>"));
  assert.ok(words(desktop).includes("Private"));
  assert.ok(words(desktop).includes("larger than 8 GB"));
  assert.ok(words(desktop).includes("starts with a dot or dash"));
  assert.deepEqual(actions(desktop.page).filter((id) => id.startsWith("clone:")), ["clone:octo:site", `clone:octo:${"n".repeat(100)}`]);
});

test("Clone asks for that repository, and a declined confirm says nothing", async () => {
  const { plugin, drawn } = await open({ "github.clone": refused("owner_declined") });
  await plugin.act("clone:octo:site.io");
  assert.deepEqual(plugin.calls.at(-1), ["github.clone", { full_name: "octo/site.io" }]);
  assert.ok(!words(await drawn()).includes("didn't work"));
});

test("search covers every page read and Show more reads the next one", async () => {
  const { plugin, drawn, desktop } = await open({
    "github.repos": pages(
      page([repo("octo/site")], { more: true }),
      page([repo("acme/Widget-API"), repo("octo/site")], { more: true }),
    ),
  });
  assert.deepEqual(actions(desktop.page).filter((id) => id.startsWith("clone:")), ["clone:octo:site", "clone:acme:Widget-API"]);
  assert.ok(actions(desktop.page).includes("load:3"));
  await plugin.act("load:3");
  assert.deepEqual(loads(plugin), [3]);
  await plugin.act("search", { query: " widget " });
  const found = await drawn();
  assert.deepEqual(actions(found.page).filter((id) => id.startsWith("clone:")), ["clone:acme:Widget-API"]);
  assert.ok(words(found).includes("Search covers the 2 loaded."));
  await plugin.act("search", { query: "nothing" });
  assert.ok(words(await drawn()).includes('No repositories match "nothing".'));
  await plugin.act("clear");
  assert.equal(actions((await drawn()).page).filter((id) => id.startsWith("clone:")).length, 2);
});

test("a next page under way or failed says so in place of Show more", async () => {
  const stored = page([repo("octo/site")], { more: true });
  const busy = await open({ "github.repos": (input) => (input.page === 1 ? ok(stored) : unread({ loading: true })) });
  assert.ok(words(busy.desktop).includes("Loading more..."));
  assert.ok(!actions(busy.desktop.page).some((id) => id.startsWith("load:")));
  const lost = await open({ "github.repos": (input) => (input.page === 1 ? ok(stored) : unread({ problem: "github_unreachable" })) });
  assert.ok(words(lost.desktop).includes("Couldn't reach GitHub."));
  assert.ok(actions(lost.desktop.page).includes("load:2"));
});

test("a very long list draws a bounded number of rows and says so", async () => {
  const many = (at) => Array.from({ length: 50 }, (_, index) => repo(`octo/r${at}-${index}`, { is_private: true }));
  const { desktop } = await open({ "github.repos": (input) => ok(page(many(input.page), { more: true })) });
  assert.equal(actions(desktop.page).filter((id) => id.startsWith("clone:")).length, 200);
  assert.ok(words(desktop).includes("Showing 200 of 1000. Search to find the others."));
});

test("no repositories says so", async () => {
  const { desktop } = await open({ "github.repos": pages(page([])) });
  assert.ok(words(desktop).includes("No repositories on this account."));
});

test("a clone under way shows itself and offers no other clone", async () => {
  const { desktop } = await open({ "github.clone_status": clone("running", { full_name: "octo/site" }) });
  assert.ok(words(desktop).includes("Cloning octo/site. You can leave this page; it carries on."));
  assert.ok(!actions(desktop.page).some((id) => id.startsWith("clone:")));
});

test("a finished clone says the folder is on Home and offers the way there", async () => {
  const { desktop } = await open({
    "github.clone_status": clone("done", { full_name: "octo/site", folder: "/Users/o/Projects/site" }),
  });
  assert.ok(words(desktop).includes("octo/site is cloned into /Users/o/Projects/site."));
  assert.ok(words(desktop).includes('It is on Home under "In your projects folder".'));
  assert.ok(words(desktop).includes("Go to Home"));
  assert.deepEqual(actions(desktop.page).filter((id) => id === "go:home"), ["go:home"]);
});

const connector = [
  "../../../plugins/t2/github/src/repos.rs", "../../host/src/git_remote/clone.rs",
].map((path) => readFileSync(new URL(path, import.meta.url), "utf8")).join("\n");
const CODES = [...new Set([
  ...[...connector.matchAll(/"((?:github|projects_home|clone)_[a-z_]+)"/gu)].map((match) => match[1]),
  "cap_provider_absent", "github_git_missing", "github_git_replaceable", "github_git_second_name", "github_job_invalid", "github_not_ready", "github_input_too_large",
])].filter((code) => !["clone_status", "github_repo_name"].includes(code));

test("every code the connector can answer has its own words with a next step, on each surface", async () => {
  assert.ok(CODES.length >= 20, CODES.join());
  const fallback = "That didn't work. Try again.";
  for (const code of CODES) {
    const stopped = await open({ "github.clone_status": clone("stopped", { full_name: "octo/site", code }) });
    const listed = await open({ "github.repos": pages(page([], { problem: code })) });
    const pressed = await open({ "github.clone": refused(code) });
    await pressed.plugin.act("clone:octo:site");
    for (const shown of [words(stopped.desktop), words(listed.desktop), words(await pressed.drawn())]) {
      assert.ok(!shown.includes(fallback), `${code} has no words`);
      assert.ok(!shown.includes(code), `${code} is shown raw`);
    }
    assert.ok(words(stopped.desktop).includes("Couldn't clone octo/site."), code);
  }
});

test("a code about the projects folder offers the way to choose it", async () => {
  const { desktop } = await open({ "github.clone_status": clone("stopped", { full_name: "octo/site", code: "projects_home_unset" }) });
  assert.ok(actions(desktop.page).includes("go:settings:home"));
});

test("a refused read of the list says so with a way to try again", async () => {
  const { desktop } = await open({ "github.repos": refused("storage_offline") });
  assert.ok(words(desktop).includes("That didn't work. Try again."));
  assert.ok(actions(desktop.page).includes("reload"));
});

test("the settings page offers the clone page to a signed-in owner and loads the list on the way", async () => {
  const { plugin } = await open();
  const account = async () => plugin.render({ page: "account" });
  assert.ok(actions((await account()).page).includes("clone-open"));
  await plugin.act("clone-open");
  assert.deepEqual(loads(plugin), [1]);
  assert.equal((await account()).go, "go:clone");
});

test("a git with a second name is to be installed for all users, on each surface", async () => {
  const code = "github_git_second_name";
  const stopped = await open({ "github.clone_status": clone("stopped", { full_name: "octo/site", code }) });
  const listed = await open({ "github.repos": pages(page([], { problem: code })) });
  for (const shown of [words(stopped.desktop), words(listed.desktop)]) {
    assert.match(shown, /Uninstall this Git\. Then install Git for all users: [^.]*"Run as administrator"/u);
  }
});
