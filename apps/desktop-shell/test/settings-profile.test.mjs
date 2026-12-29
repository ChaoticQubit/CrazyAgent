import assert from "node:assert/strict";
import test from "node:test";
import { actions, loadPlugin, ok, texts } from "./fake-host.mjs";

const EMPTY = { name: "", role: "", bio: "", preferred_stack: [], detail: "terse", initiative: "ask_first" };
const ADA = { name: "Ada", role: "Founder", bio: "Small tools.", preferred_stack: ["Rust", "SQLite"],
  detail: "detailed", initiative: "act_first" };
const TYPED = { name: " Ada ", role: "Founder", bio: "Small tools.", stack: "Rust, SQLite, , Rust",
  detail: "detailed", initiative: "act_first" };
const read = (profile, more = {}) =>
  ({ "settings.profile": ok(profile), "app_settings.save_profile": ok(null), ...more });
const found = (page, id) => page.nodes.map((node) => node.component).find((component) => component.id === id);
const shown = async (plugin) => (await plugin.render({ page: "profile" })).page;

test("Profile shows the stored fields and saves the typed ones", async () => {
  const plugin = await loadPlugin("settings-ui", read(ADA));
  const { desktop, tui } = await plugin.renderBoth({ page: "profile" });
  for (const drawn of [desktop, tui]) assert.ok(texts(drawn.page).includes("Profile"));
  assert.equal(found(desktop.page, "name").value, "Ada");
  assert.equal(found(desktop.page, "stack").value, "Rust, SQLite");
  assert.equal(found(desktop.page, "detail").selected, 1);
  assert.equal(found(desktop.page, "initiative").selected, 1);
  assert.ok(!texts(desktop.page).some((line) => /agents read this before/iu.test(line)));
  await plugin.act("profile:save", TYPED);
  assert.deepEqual(plugin.calls.at(-1), ["app_settings.save_profile", { profile: ADA }]);
  assert.ok(texts(await shown(plugin)).includes("Profile saved."));
});

test("a refused profile shows the field's sentence and keeps the typed text", async () => {
  const refused = { refused: { kind: "rejected", code: "owner_profile_bio" } };
  const plugin = await loadPlugin("settings-ui", read(EMPTY, { "app_settings.save_profile": refused }));
  await shown(plugin);
  await plugin.act("profile:save", { ...TYPED, name: "Grace" });
  const page = await shown(plugin);
  assert.ok(texts(page).some((line) => line.startsWith("Keep your bio to 1000 bytes")));
  assert.equal(found(page, "name").value, "Grace");
  assert.equal(found(page, "stack").value, "Rust, SQLite, , Rust");
  assert.equal(found(page, "detail").selected, 1);
});

test("a choice that is not one of the two saves nothing, and a refused read offers Try again", async () => {
  const plugin = await loadPlugin("settings-ui", read(EMPTY));
  await plugin.act("profile:save", { ...TYPED, detail: "loud" });
  assert.ok(!plugin.calls.some(([name]) => name === "app_settings.save_profile"));
  const down = await loadPlugin("settings-ui", { "settings.profile": { refused: { kind: "failed", code: "x" } } });
  assert.deepEqual(actions(await shown(down)), ["retry"]);
});
