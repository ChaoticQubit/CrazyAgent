import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const at = (page) => ({ page, target: { kind: "project", id: "p1" } });
const [GENERAL, ACCESS, SANDBOX, REMOVE] = ["settings", "settings-access", "settings-sandbox", "settings-remove"].map(at);
const choicesOf = () => ok({
  access: "own_branch", network: "open", levels: ["sandboxed", "own_branch"].map((id) => ({ id, unavailable: "" })),
  toolchains: [
    { id: "rust", label: "Rust", used: true, installed: true, allowed: true },
    { id: "node", label: "Node.js", used: false, installed: true, allowed: false },
  ],
  tool_cache: "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "",
});
const settings = (fixtures) => loadPlugin("project-ui", {
  "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
  "projects.setup": ok({ about: "", tech_stack: [], platforms: [], research: [], pool: null }),
  "project_policy.get": ok({ policy: '{"access":"own_branch"}', read_paths: [], hidden_paths: [], version: "3" }),
  "project_policy.choices": choicesOf(), "agent_desk.landing": ok({ branch: null, mode: "squash" }),
  "agent_desk.graph": ok({ state: "waiting", built_ms: null, commit: null, reason: null }),
  "project_policy.placed_outside": ok(false), "project_policy.move_state": ok(null), ...fixtures,
});
const fieldId = (page, prefix) => page.nodes.map((node) => node.component.id).find((id) => id?.startsWith(prefix));

const PICKS = [
  ["access:sandboxed", {}, "access:own_branch"], ["network:https", {}, "network:none"], ["toolchain:node", { "toolchain-node": "true" }, "toolchain-node"],
  ["tool_cache:per_agent", {}, "tool_cache:per_agent"], ["home_caches:keep", {}, "home_caches:clear_every_launch"],
];
const placed = (page) => page.nodes.map(({ component }) => (component.kind === "notice" ? "notice" : component.action?.id ?? component.id));

test("an access save the host refuses says why beside Save agent access and keeps the pick", async () => {
  for (const code of ["storage_failed", "confirm_refused"]) {
    for (const [id, inputs, last] of PICKS) {
      const plugin = await settings({ "project_policy.save": refused(code) });
      await plugin.render(ACCESS);
      await plugin.act(id, inputs);
      await plugin.act("access-save");
      const { page } = await plugin.render(ACCESS);
      const order = placed(page).filter((each) => each !== undefined);
      assert.deepEqual(order.slice(order.indexOf(last), order.indexOf("access-save") + 1), [last, "notice", "access-save"], `${id} ${code}`);
      assert.ok(texts(page).includes(`The access wasn't saved (${code}).`));
    }
  }
});

test("an access save refused over the hidden folders says so in words", async () => {
  for (const [code, words] of [["hidden_path_profile_refused", "couldn't load the rules"], ["hidden_path_profile_unchecked", "couldn't try these"]]) {
    const plugin = await settings({ "project_policy.save": refused(code) });
    await plugin.render(ACCESS);
    await plugin.act("network:https", {});
    await plugin.act("access-save");
    const said = texts((await plugin.render(ACCESS)).page);
    assert.ok(said.some((line) => line.includes(words)), code);
    assert.ok(!said.some((line) => line.includes(code)), code);
  }
});

test("access changed elsewhere is told in the group whose pick was dropped", async () => {
  for (const [id, inputs, last] of PICKS) {
    let version = "3";
    const plugin = await settings({
      "project_policy.get": () => ok({ policy: null, read_paths: [], hidden_paths: [], version }),
    });
    await plugin.render(ACCESS);
    await plugin.act(id, inputs);
    version = "4";
    const order = placed((await plugin.render(ACCESS)).page).filter((each) => each !== undefined);
    assert.equal(order[order.indexOf(last) + 1], "notice", id);
  }
});

test("a folder save the host refuses says why beside the button of its own list", async () => {
  for (const kind of ["read", "hidden"]) {
    const plugin = await settings({ "project_policy.save": refused("confirm_refused"), "project_policy.folder_history": ok(false) });
    const { page } = await plugin.render(SANDBOX);
    await plugin.act(`${kind}-add`, { [fieldId(page, `${kind}-path`)]: "/srv/new" });
    await plugin.act(`${kind}-save`);
    const after = (await plugin.render(SANDBOX)).page;
    const order = placed(after).filter((each) => ["notice", "read-add", "read-save", "hidden-add", "hidden-save"].includes(each));
    assert.deepEqual(order, kind === "read" ? ["read-add", "notice", "read-save", "hidden-add"] : ["read-add", "hidden-add", "notice", "notice", "hidden-save"]);
    assert.ok(texts(after).includes("The folders weren't saved (confirm_refused)."));
    const beside = after.nodes.map(({ component }) => component)
      .filter((component) => component.kind === "notice" || component.action?.id === `${kind}-save`);
    assert.equal(beside[beside.findIndex((component) => component.action?.id === `${kind}-save`) - 1].text, "The folders weren't saved (confirm_refused).", kind);
  }
});

test("a landing pick the host refuses after the owner's yes says so", async () => {
  const plugin = await settings({ "agent_desk.save_landing": refused("confirm_refused") });
  await plugin.render(GENERAL);
  await plugin.act("landing:merge");
  assert.ok(placed((await plugin.render(GENERAL)).page).includes("notice"));
});

test("a removal held back by what a terminal or the editor left says what may still run", async () => {
  for (const [code, words] of [["projects_terminals_unended", /one of this project's terminals may still be running[^]*Activity names it: quit it, then try again[^]*If this stays, restart this computer\./u],
    ["projects_editor_unended", /editor was stopped, but a program it started may still be running[^]*Activity names it: quit it, then try again[^]*If this stays, restart this computer\./u]]) {
    for (const [name, act] of [["projects.remove", "remove"], ["owner.trash_project", "trash"]]) {
      const plugin = await settings({ [name]: refused(code) });
      await plugin.render(REMOVE);
      await plugin.act(act);
      const shown = texts((await plugin.render(REMOVE)).page).join("\n");
      assert.match(shown, words);
      assert.doesNotMatch(shown, /Project removed/u);
    }
  }
});
