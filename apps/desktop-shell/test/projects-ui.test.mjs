import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const projects = (count) => Array.from({ length: count }, (_, at) => ({ id: `p${at + 1}`, name: `Project ${at + 1}` }));
const served = (all) => ({
  "projects.cards": ({ after, limit }) => {
    const from = after === null ? 0 : all.findIndex((card) => card.id === after) + 1;
    return ok({ cards: all.slice(from, from + limit), more: from + limit < all.length });
  },
});

test("33 projects show 32 cards and More reads after the 32nd", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(33)));
  const first = (await plugin.render({ page: "projects" })).page;
  assert.equal(first.nodes.filter((node) => node.component.kind === "card").length, 32);
  assert.ok(texts(first).includes("Project 32") && !texts(first).includes("Project 33"));
  assert.equal(actions(first)[0], "go:project:overview:p1");
  assert.ok(actions(first).includes("more:p32"));
  await plugin.act("more:p32");
  const second = (await plugin.render({ page: "projects" })).page;
  assert.deepEqual(plugin.calls.at(-1), ["projects.cards", { after: "p32", limit: 32 }]);
  assert.ok(texts(second).includes("Project 33"));
  assert.ok(actions(second).includes("first"));
});

test("a refused projects.cards falls back to projects.list, on the desktop and the TUI", async () => {
  const plugin = await loadPlugin("projects-ui", {
    "projects.cards": refused("unknown_capability"),
    "projects.list": ok({ items: [{ id: "p1", name: "a\u202eb", repository_count: 1 }], more: false }),
  });
  const { desktop, tui } = await plugin.renderBoth({ page: "projects" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("a b"));
  assert.ok(plugin.calls.some(([name]) => name === "projects.list"));
});

test("no projects shows the empty state and a refused read shows the load error", async () => {
  const empty = await loadPlugin("projects-ui", served([]));
  assert.ok(texts((await empty.render()).page).includes("No projects yet"));
  const down = await loadPlugin("projects-ui", { "projects.cards": refused(), "projects.list": refused() });
  const { page } = await down.render();
  assert.ok(texts(page).includes("Couldn't load your projects."));
  assert.deepEqual(actions(page), ["retry"]);
});

test("the sidebar page lists each project as a link", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(2)));
  const { page } = await plugin.render({ page: "nav" });
  assert.deepEqual(actions(page), ["go:project:overview:p1", "go:project:overview:p2"]);
});

test("the sidebar pages through 64 projects within the host's page limit", async () => {
  const plugin = await loadPlugin("projects-ui", served(projects(65)));
  const { page } = await plugin.render({ page: "nav" });
  assert.equal(actions(page).length, 64);
  assert.ok(texts(page).includes("More projects are on Home"));
});
