import assert from "node:assert/strict";
import { test } from "node:test";
import { hashForAction } from "../frontend/go.js";
import { PLACES } from "../frontend/places.js";
import { parseRoute } from "../frontend/route.js";
import { actions, loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PAGE = { page: "home" };
const guide = (change = {}) => ok({ hidden: false, project: false, agent: false, question: false, accepted: false, ...change });
const projects = (...ids) => ok({ items: ids.map((id) => ({ id, name: id, folder: id })), more: false });
const open = (fixtures) => loadPlugin("guide-ui", { "projects.list": projects("p1"), "app_settings.hide_guide": ok(null), ...fixtures });
const drawn = async (plugin) => (await plugin.renderBoth(PAGE)).desktop.page;

test("two ticks show 2 of 4 done, and each open step opens its page of the first project", async () => {
  const plugin = await open({ "settings.guide": guide({ project: true, agent: true }) });
  const page = await drawn(plugin);
  assert.ok(texts(page).includes("Learn CrazyAgent"));
  assert.ok(texts(page).includes("2 of 4 done"));
  assert.ok(texts(page).includes("More to look at"));
  assert.deepEqual(actions(page), [
    "go:project:questions:p1", "go:project:changes:p1",
    "go:project:terminals:p1", "go:project:context:p1", "go:metrics", "guide:hide",
  ]);
});

test("with no project the steps have no links", async () => {
  const plugin = await open({ "settings.guide": guide(), "projects.list": projects() });
  const page = await drawn(plugin);
  assert.ok(texts(page).includes("0 of 4 done"));
  assert.deepEqual(actions(page), ["guide:hide"]);
});

test("a hidden guide, a finished one and a refused read draw nothing", async () => {
  for (const read of [guide({ hidden: true }), guide({ project: true, agent: true, question: true, accepted: true }), refused()]) {
    const plugin = await open({ "settings.guide": read });
    const page = await drawn(plugin);
    assert.deepEqual(actions(page), []);
    assert.ok(!texts(page).includes("Learn CrazyAgent"));
  }
});

test("Hide guide saves the choice", async () => {
  const plugin = await open({ "settings.guide": guide() });
  await plugin.render(PAGE);
  await plugin.act("guide:hide");
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.hide_guide", { hide: true }]);
});

test("every link of the guide opens a page that exists", async () => {
  const plugin = await open({ "settings.guide": guide() });
  const links = actions(await drawn(plugin)).filter((id) => id.startsWith("go:"));
  assert.equal(links.length, 6);
  for (const id of links) {
    const { name, tab, area } = parseRoute(hashForAction(id));
    const key = [name, tab ?? area].filter(Boolean).join("/");
    assert.ok(PLACES.some((place) => place.slot === "main" && place.route === key), `${id} opens ${key}`);
  }
});
