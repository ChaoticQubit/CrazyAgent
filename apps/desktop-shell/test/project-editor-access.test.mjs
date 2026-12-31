import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const ACCESS = { page: "settings-access", target: { kind: "project", id: "p1" } };
const FILES = "IDE changes in agent folders";
const HOOKS = "IDE git runs the project's hooks";

/** The project page over a stored policy that a save replaces. Inputs: the policy as text or
 * null and what the host answers instead. Output: the plugin and the stored state. */
async function stored(policy, over = {}) {
  const held = { policy, version: 3 };
  const plugin = await loadPlugin("project-ui", {
    "projects.list": ok({ items: [{ id: "p1", name: "Alpha", repository_count: 1 }], more: false }),
    "project_policy.get": () => ok({ policy: held.policy, read_paths: ["/srv/docs"], hidden_paths: ["/srv/private"], version: `${held.version}` }),
    "project_policy.choices": () => ok({
      access: JSON.parse(held.policy ?? '{"access":"sandboxed"}').access, network: "open", toolchains: [],
      levels: ["sandboxed", "own_branch", "full"].map((id) => ({ id, unavailable: "" })),
      tool_cache: JSON.parse(held.policy ?? "{}").tool_cache ?? "shared", tool_cache_unavailable: "", home_caches: "clear_when_raised", home_caches_unavailable: "",
    }),
    "project_policy.save": (input) => {
      if (input.version !== `${held.version}`) return refused("stale_revision");
      Object.assign(held, { policy: input.policy, version: held.version + 1 });
      return ok(`${held.version}`);
    },
    ...over,
  });
  const saves = () => plugin.calls.filter(([name]) => name === "project_policy.save").map(([, input]) => input);
  return { plugin, held, saves };
}

const controls = (page) => new Map(page.nodes.map(({ component }) => [component.id, component]));

test("the two editor choices show what is stored, on both surfaces", async () => {
  const { plugin } = await stored('{"access":"own_branch","toolchains":[],"ide_git_hooks":true,"ide_agent_files":"read_only"}');
  const { desktop, tui } = await plugin.renderBoth(ACCESS);
  for (const { page } of [desktop, tui]) {
    const files = controls(page).get("editor-files");
    assert.equal(files.label, FILES);
    assert.deepEqual(files.choices.map(({ label }) => label), ["Allow all changes", "No delete or rename", "Read only"]);
    assert.equal(files.selected, 2);
    const hooks = controls(page).get("editor-hooks");
    assert.deepEqual([hooks.label, hooks.on], [HOOKS, true]);
  }
  const first = await (await stored(null)).plugin.render(ACCESS);
  assert.equal(controls(first.page).get("editor-files").selected, 0);
  assert.equal(controls(first.page).get("editor-hooks").on, false);
});

test("a pick saves at once and keeps everything else that is stored", async () => {
  const before = { access: "own_branch", network: "https", toolchains: [{ toolchain: "rust", allowed: false }], tool_cache: "per_agent" };
  const { plugin, held, saves } = await stored(JSON.stringify(before));
  await plugin.render(ACCESS);
  await plugin.act("editor:files:allow_all", { "editor-files": "read_only" });
  await plugin.act("editor:hooks:false", { "editor-hooks": "true" });
  assert.deepEqual(JSON.parse(held.policy), { ...before, ide_agent_files: "read_only", ide_git_hooks: true });
  assert.deepEqual(saves().map((each) => [each.project, each.read_paths, each.hidden_paths]), [
    ["p1", ["/srv/docs"], ["/srv/private"]], ["p1", ["/srv/docs"], ["/srv/private"]],
  ]);
  const page = (await plugin.render(ACCESS)).page;
  const lines = texts(page);
  assert.equal(lines[lines.indexOf("IDE") + 1], "Saved");
  assert.equal(controls(page).get("editor-files").selected, 2);
});

test("a project with nothing stored gets a whole policy", async () => {
  const { plugin, held } = await stored(null);
  await plugin.render(ACCESS);
  await plugin.act("editor:hooks:false", { "editor-hooks": "true" });
  assert.deepEqual(JSON.parse(held.policy), { access: "sandboxed", toolchains: [], ide_git_hooks: true });
});

test("a pick that is not offered or changes nothing saves nothing", async () => {
  const { plugin, saves } = await stored(null);
  await plugin.render(ACCESS);
  await plugin.act("editor:files:allow_all", { "editor-files": "everything" });
  await plugin.act("editor:files:allow_all", { "editor-files": "allow_all" });
  await plugin.act("editor:access:sandboxed", { "editor-access": "full" });
  assert.deepEqual(saves(), []);
});

test("a pick made on what changed elsewhere is not saved and says so", async () => {
  const { plugin, held, saves } = await stored(null);
  await plugin.render(ACCESS);
  held.policy = '{"access":"sandboxed","toolchains":[],"ide_agent_files":"no_delete_or_rename"}';
  await plugin.act("editor:files:allow_all", { "editor-files": "read_only" });
  assert.deepEqual(saves(), []);
  const lines = texts((await plugin.render(ACCESS)).page);
  assert.ok(lines.some((line) => line.startsWith("This changed elsewhere")), lines.join("\n"));
});

test("an unsaved pick above is kept: the editor's choices wait until it is saved or undone", async () => {
  const { plugin, saves } = await stored(null);
  await plugin.render(ACCESS);
  await plugin.act("access:own_branch");
  const waiting = (await plugin.render(ACCESS)).page;
  assert.equal(controls(waiting).has("editor-files"), false);
  assert.ok(texts(waiting).some((line) => line.startsWith("Save or undo your change above")));
  await plugin.act("editor:hooks:false", { "editor-hooks": "true" });
  assert.deepEqual(saves(), []);
  await plugin.act("access-save");
  assert.deepEqual(saves().map(({ policy }) => JSON.parse(policy).access), ["own_branch"]);
  assert.equal(controls((await plugin.render(ACCESS)).page).has("editor-files"), true);
});

test("a refused save says so, and one the owner declines says nothing", async () => {
  for (const [code, said] of [["storage_failed", true], ["confirm_refused", true], ["owner_declined", false]]) {
    const { plugin } = await stored(null, { "project_policy.save": refused(code) });
    await plugin.render(ACCESS);
    await plugin.act("editor:hooks:false", { "editor-hooks": "true" });
    const lines = texts((await plugin.render(ACCESS)).page);
    assert.equal(lines.some((line) => line.startsWith("Your pick wasn't saved")), said, code);
  }
});

test("Full access says that the choice about agents' folders does not apply", async () => {
  const line = "Full access runs the editor without a sandbox, so this choice doesn't apply.";
  const full = await (await stored('{"access":"full","toolchains":[]}')).plugin.render(ACCESS);
  assert.ok(texts(full.page).includes(line));
  const confined = await (await stored(null)).plugin.render(ACCESS);
  assert.ok(!texts(confined.page).includes(line));
});
