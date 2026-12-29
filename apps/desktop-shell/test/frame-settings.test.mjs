import assert from "node:assert/strict";
import test from "node:test";
import { PLACES } from "../frontend/places.js";
import { laterNames, openArea, shownGroups } from "../frontend/settings.js";

const at = (route) => ({ route, slot: "main", plugin: "alpha", page: "one", label: "One", target: null });

test("Settings lists the placed areas and names every other one as coming later", () => {
  const places = [at("settings/quit"), at("settings/pools"), at("project/ide")];
  assert.deepEqual(shownGroups(places).map((group) => [group.title, group.areas.map((area) => area.label)]),
    [["Access", ["Pools"]], ["Agents", ["Quitting"]]]);
  const later = laterNames(places);
  for (const name of ["Plugins and skills", "Pack", "Memory", "Master", "Restore 2.4", "App plugins", "GitHub", "Profile", "Conversation"]) {
    assert.ok(later.includes(name), name);
  }
  assert.ok(!later.includes("Pools") && !later.includes("Quitting") && !later.includes("IDE"));
  assert.ok(later.includes("Right-click menus.") && later.includes("MCP servers for agents, and a switch for each tool."));
});

test("an area with no page opens the first placed one, else the later list", () => {
  const places = [at("settings/quit")];
  assert.equal(openArea(places, "accounts"), "quit");
  assert.equal(openArea(places, "quit"), "quit");
  assert.equal(openArea(places, "later"), "later");
  assert.equal(openArea(PLACES.filter((row) => !row.route.startsWith("settings/")), "accounts"), "later");
});

test("the Projects folder area opens itself, not the first area", () => {
  assert.equal(openArea(PLACES, "home"), "home");
});
