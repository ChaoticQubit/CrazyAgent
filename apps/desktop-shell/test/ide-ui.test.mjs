import assert from "node:assert/strict";
import { test } from "node:test";
import { DESKTOP_ONLY_LINE, tuiForm } from "../../../crates/sdk/ts/src/ui.ts";
import { view } from "../frontend/view.js";
import { loadPlugin } from "./fake-host.mjs";
import { PLACES, projectTabs } from "../frontend/places.js";

const INPUT = { page: "ide", target: { kind: "project", id: "p1" } };
const boxes = (reply) => reply.page.nodes.map((node) => node.component).filter((each) => each.kind === "desktop_only");
const drawn = (node, found = []) => {
  if (node === null || typeof node !== "object") return found;
  found.push(node);
  for (const kid of node.kids ?? []) drawn(kid, found);
  return found;
};

test("the IDE tab is a box for the project's editor and calls nothing", async () => {
  const plugin = await loadPlugin("ide-ui");
  const { desktop, tui } = await plugin.renderBoth(INPUT);
  assert.deepEqual(plugin.calls, []);
  assert.deepEqual(boxes(desktop), [{ kind: "desktop_only", feature: "editor", title: "Editor", handle: "p1" }]);
  assert.deepEqual(tuiForm(boxes(tui)[0]), { form: "line", line: DESKTOP_ONLY_LINE });
});

test("the desktop draws the box the editor is placed over, named by its project", async () => {
  const plugin = await loadPlugin("ide-ui");
  const reply = await plugin.render(INPUT);
  const sections = drawn(view(reply.page, "t")).filter((node) => node.tag === "section");
  assert.deepEqual(sections.map((node) => [node.cls, node.attrs["data-run"]]), [["editor-box", "p1"]]);
});

test("a page with no project names none", async () => {
  const plugin = await loadPlugin("ide-ui");
  const reply = await plugin.render({ page: "ide", target: { kind: "none" } });
  assert.equal(boxes(reply)[0].handle, undefined);
});

test("a project has an IDE tab", () => {
  assert.ok(projectTabs(PLACES).some((tab) => tab.segment === "ide" && tab.label === "IDE"));
});
