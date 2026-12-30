import assert from "node:assert/strict";
import { test } from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const HOME = { page: "home" };
const FOUND = { page: "found" };
const SETUP = { page: "setup" };
const account = (id, label, signed_in) => ({ id: String(id), provider: "openai", label, limited: false, five_hour: null, weekly: null, signed_in });
const reads = (extra = {}) => ({
  "model.accounts": ok({ items: [account(1, "Work", true)], more: false }),
  "model.pools": ok({ pools: [{ id: "main", name: "Main", members: ["1"], projects: [], strategy: null, fallback_allowed: false }] }),
  "questions.counts": ok({ counts: [], next: null }),
  "projects.list": ok({ items: [], more: false }),
  "projects.cards": ok({ cards: [], more: false }),
  "projects.home": ok({ set: true, readable: true }),
  "projects.found": ok({ folders: [], more: false, readable: true }),
  "projects.overview": ok({ tabs: [], refresh: { overview: "off", apply: "always_ask", roadmap: "off" } }),
  "projects.roadmap": ok({ text: "", version: "0", edited: false, proposal: null, proposal_version: "0" }),
  "harness.list": ok([{ id: "codex", name: "Codex", path: null, version: null, chosen: false }]),
  "setup.status": ok([{ id: "uv", path: "/bin/uv", version: null, installable: true }]),
  "setup.skipped": ok(["tools", "harnesses", "accounts"]),
  ...extra,
});
const drawn = async (plugin, input = HOME) => (await plugin.render(input)).page;
const adds = (page) => actions(page).filter((id) => id.startsWith("adopt:"));

test("waiting questions lead Needs you, by project name, and open that project's questions", async () => {
  const plugin = await loadPlugin("dashboard-ui", reads({
    "questions.counts": ok({ counts: [{ project: "p1", pending: 2 }], next: null }),
    "projects.list": ok({ items: [{ id: "p1", name: "Atlas", repository_count: 1 }], more: false }),
  }));
  const { desktop, tui } = await plugin.renderBoth(HOME);
  for (const shown of [desktop.page, tui.page]) {
    assert.ok(texts(shown).includes("Needs you"));
    assert.ok(texts(shown).includes("Atlas: 2 questions wait for you."));
    assert.ok(actions(shown).includes("go:project:questions:p1"));
  }
});

test("Needs you shows three rows until Show all", async () => {
  const counts = ["p1", "p2", "p3", "p4"].map((project) => ({ project, pending: 1 }));
  const plugin = await loadPlugin("dashboard-ui", reads({ "questions.counts": ok({ counts, next: null }) }));
  const shown = await drawn(plugin);
  assert.ok(actions(shown).includes("needs:toggle"));
  assert.ok(!actions(shown).includes("go:project:questions:p4"));
  await plugin.act("needs:toggle");
  assert.ok(actions(await drawn(plugin)).includes("go:project:questions:p4"));
});

test("setup steps show until an account is ready and a pool exists", async () => {
  const plugin = await loadPlugin("dashboard-ui", reads({
    "model.accounts": ok({ items: [account(1, "Work", false), account(2, "Work", false)], more: false }),
    "model.pools": ok({ pools: [] }),
  }));
  const shown = await drawn(plugin, SETUP);
  for (const words of ["Get set up", "1 of 4 done", "0 of 1 harnesses ready on this computer.", "Add an account", "Create a pool"]) {
    assert.ok(texts(shown).includes(words), words);
  }
  assert.ok(actions(shown).includes("go:settings:pools"));
  assert.ok(texts(await drawn(plugin)).includes("2 openai accounts named Work aren't signed in."));
  const done = await loadPlugin("dashboard-ui", reads());
  assert.ok(!texts(await drawn(done, SETUP)).includes("Get set up"));
});

test("the harness step is done only when every harness is on this computer", async () => {
  const codex = { id: "codex", name: "Codex", version: null, chosen: false };
  const claude = { ...codex, id: "claude-code", name: "Claude Code", path: "/bin/claude" };
  for (const [path, counted] of [["/bin/codex", "2 of 4 done"], [null, "1 of 4 done"]]) {
    const plugin = await loadPlugin("dashboard-ui", reads({ "model.pools": ok({ pools: [] }), "model.accounts": ok({ items: [account(1, "Work", false)], more: false }), "harness.list": ok([{ ...codex, path }, claude]) }));
    const seen = texts(await drawn(plugin, SETUP));
    assert.ok(seen.includes(counted), `${path}: ${seen.filter((one) => / done$/.test(one))}`);
  }
});

test("a missing tool keeps the panel up and a refused tool read hides only that step", async () => {
  const missing = await loadPlugin("dashboard-ui", reads({
    "setup.status": ok([{ id: "node", path: null, version: null, installable: true }]),
  }));
  const shown = await drawn(missing, SETUP);
  assert.ok(texts(shown).includes("Missing: node."));
  assert.ok(actions(shown).includes("go:settings:harnesses"));
  const unread = await loadPlugin("dashboard-ui", reads({ "model.pools": ok({ pools: [] }), "setup.status": refused() }));
  const seen = texts(await drawn(unread, SETUP));
  assert.ok(seen.includes("Create a pool") && seen.includes("1 of 3 done") && !seen.includes("Install tools"));
});

test("found folders skip projects, keep their order and Add project adopts one", async () => {
  const plugin = await loadPlugin("dashboard-ui", reads({
    "projects.list": ok({ items: [{ id: "p1", name: "Renamed", repository_count: 1 }], more: false }),
    "projects.cards": ok({ cards: [{ id: "p1", name: "Renamed", folder: "beta" }], more: false }),
    "projects.found": ok({ folders: ["alpha", "beta", "Gamma App"], more: false, readable: true }),
    "projects.adopt": ok({ id: "gamma-1", name: "Gamma App", repository_count: 0 }), "github.prompt_load": ok(null),
  }));
  const shown = texts(await drawn(plugin, FOUND));
  assert.ok(!shown.includes("beta"));
  assert.ok(shown.indexOf("alpha") < shown.indexOf("Gamma App"));
  await plugin.act(adds(await drawn(plugin, FOUND))[1]);
  assert.deepEqual(plugin.calls.slice(-2), [["projects.adopt", { folder: "Gamma App" }], ["github.prompt_load", { project: "gamma-1" }]]);
  assert.ok(texts(await drawn(plugin, FOUND)).includes("Gamma App was added."));
});

test("a press on an earlier list adds nothing and says the list changed", async () => {
  let listed = ["beta", "gamma"];
  const plugin = await loadPlugin("dashboard-ui", reads({
    "projects.found": () => ok({ folders: listed, more: false, readable: true }),
    "projects.adopt": ok({ id: "beta-1", name: "beta" }),
  }));
  const [, gamma] = adds(await drawn(plugin, FOUND));
  assert.deepEqual(adds(await drawn(plugin, FOUND))[1], gamma, "the same list keeps its presses");
  listed = ["alpha", "beta", "gamma"];
  await drawn(plugin, FOUND);
  await plugin.act(gamma);
  assert.deepEqual(plugin.calls.filter(([name]) => name === "projects.adopt"), []);
  assert.ok(texts(await drawn(plugin, FOUND)).includes("The list of folders changed, so nothing was added. Press Add project on the folder you want."));
});

test("a long folder list pages from the last name read", async () => {
  const plugin = await loadPlugin("dashboard-ui", reads({ "projects.found": ok({ folders: ["a", "b"], more: true, readable: true }) }));
  await drawn(plugin, FOUND);
  await plugin.act("found:more");
  assert.ok(actions(await drawn(plugin, FOUND)).includes("found:first"));
  assert.deepEqual(plugin.calls.at(-1), ["projects.found", { after: "b", limit: 32 }]);
});

test("no saved folder, refused reads and a refused adopt each say so or hide", async () => {
  const unset = await loadPlugin("dashboard-ui", reads({ "projects.home": ok({ set: false, readable: false }) }));
  assert.ok(!texts(await drawn(unset, FOUND)).includes("In your projects folder"), "first-run asks for the folder");
  const down = await loadPlugin("dashboard-ui", reads({
    "model.accounts": refused(), "model.pools": refused(), "questions.counts": refused(), "projects.home": refused(),
  }));
  const shown = await drawn(down);
  assert.ok(texts(shown).includes("Couldn't load your questions."));
  assert.ok(!texts(await drawn(down, SETUP)).includes("Get set up"));
  assert.deepEqual(actions(shown), ["retry"]);
  const gone = await loadPlugin("dashboard-ui", reads({
    "projects.found": ok({ folders: ["alpha"], more: false, readable: true }), "projects.adopt": refused("projects_folder_unknown"),
  }));
    await gone.act(adds(await drawn(gone, FOUND))[0]);
  assert.ok(texts(await drawn(gone, FOUND)).includes("That folder is no longer in your projects folder."));
});

test("while the first-run steps show, Get set up does not", async () => {
  const fresh = { "model.accounts": ok({ items: [], more: false }), "model.pools": ok({ pools: [] }), "setup.skipped": ok([]) };
  const plugin = await loadPlugin("dashboard-ui", reads(fresh));
  assert.ok(!texts(await drawn(plugin, SETUP)).includes("Get set up"));
  const skipped = await loadPlugin("dashboard-ui", reads({ ...fresh, "setup.skipped": ok(["harnesses", "accounts"]) }));
  assert.ok(texts(await drawn(skipped, SETUP)).includes("Get set up"));
});

test("setup counts 40 accounts by paging within the host's page limit", async () => {
  const all = Array.from({ length: 40 }, (_, at) => account(at + 1, `A${at + 1}`, true));
  const plugin = await loadPlugin("dashboard-ui", reads({
    "model.accounts": ({ after, limit }) => {
      const from = after === null ? 0 : all.findIndex((item) => item.id === String(after)) + 1;
      return ok({ items: all.slice(from, from + limit), more: from + limit < all.length });
    },
    "model.pools": ok({ pools: [] }),
  }));
  assert.ok(texts(await drawn(plugin, SETUP)).includes("40 accounts are ready for agents."));
});

test("Get set up waits while the first-run folder step shows", async () => {
  const fresh = { "model.pools": ok({ pools: [] }), "setup.skipped": ok(["harnesses", "accounts"]) };
  const unset = await loadPlugin("dashboard-ui", reads({ ...fresh, "projects.home": ok({ set: false, readable: true }) }));
  assert.ok(!texts(await drawn(unset, SETUP)).includes("Get set up"));
});

test("Home lists each project with a waiting overview or roadmap proposal", async () => {
  const tabs = (proposal) => ({ tabs: [{ tab: "features", text: "", version: "0", edited: false, proposal, proposal_version: "1" }], refresh: { overview: "off", apply: "always_ask", roadmap: "off" } });
  const plugin = await loadPlugin("dashboard-ui", reads({
    "projects.list": ok({ items: [{ id: "p1", name: "Atlas", repository_count: 1 }, { id: "p2", name: "Quiet", repository_count: 1 }], more: false }),
    "projects.overview": ({ project }) => ok(tabs(project === "p1" ? "eA==" : null)),
    "projects.roadmap": ({ project }) => ok({ text: "", version: "0", edited: false, proposal: project === "p1" ? "eA==" : null, proposal_version: "1" }),
  }));
  const page = await drawn(plugin);
  assert.ok(texts(page).includes("Atlas: a proposed overview and roadmap wait for you."));
  assert.ok(actions(page).includes("go:project:overview:p1"));
  assert.ok(!actions(page).includes("go:project:overview:p2"));
});

test("set-up that is done stays away, and a refused tool read does not count as done", async () => {
  const done = await loadPlugin("dashboard-ui", reads());
  assert.equal((await done.render(SETUP)).keep, "done");
  const unread = await loadPlugin("dashboard-ui", reads({ "setup.status": refused() }));
  assert.equal((await unread.render(SETUP)).keep, undefined);
  const later = await loadPlugin("dashboard-ui", reads({ "model.pools": ok({ pools: [] }) }));
  const shown = await later.render({ ...SETUP, keep: "done" });
  assert.equal(shown.page.nodes.length, 1);
  assert.deepEqual(later.calls, []);
});

test("each part of Home draws only itself, and only found folders are read again on focus", async () => {
  const plugin = await loadPlugin("dashboard-ui", reads({
    "model.pools": ok({ pools: [] }),
    "projects.found": ok({ folders: ["atlas"], more: false, readable: true }),
    "questions.counts": ok({ counts: [{ project: "p1", pending: 1 }], next: null }),
  }));
  const parts = [HOME, FOUND, SETUP];
  const heads = ["Needs you", "In your projects folder", "Get set up"];
  for (const [at, part] of parts.entries()) {
    const shown = await plugin.render(part);
    assert.deepEqual(heads.filter((words) => texts(shown.page).includes(words)), [heads[at]]);
    assert.equal(shown.kinds.includes("window.Focused"), part === FOUND);
    if (part !== HOME) assert.ok(shown.kinds.includes("setup.SetupSkipped"), "leaving the first run draws it again");
  }
});

test("the window getting focus again and again feeds one read until a moment has passed", async () => {
  const { FOCUSED, watchFocus } = await import(new URL("../frontend/shell.js", import.meta.url).href);
  const fed = [];
  let now = 10000;
  let focus = null;
  watchFocus({ addEventListener: (type, run) => { if (type === "focus") focus = run; } }, () => now, (kinds) => fed.push(kinds));
  for (let at = 0; at < 20; at += 1) focus();
  assert.deepEqual(fed, [[FOCUSED]]);
  now += 5000;
  focus();
  assert.equal(fed.length, 2);
});
