import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const target = { kind: "project", id: "p1" };
const agent = {
  id: "ag-1", project: "p1", harness: "claude-code", task: "Task", state: "stopped", branch: "agent/ag-1", base: "b",
  target: "main", terminal: false, started_ms: "0",
};
const file = {
  old_path: "a.rs", new_path: "a.rs", status: "modified", old_mode: 0o100644, new_mode: 0o100644, similarity: null,
  binary: false, hunks: 1,
};
const fixtures = (lines, over = {}) => ({
  "agent_desk.list": ok({ items: [agent], more: false }),
  "agent_desk.diff": ok({
    files: [file], total: 1, cut: false, tree: "a".repeat(40), pages: 1, continued: false,
    lines: Buffer.from(lines.map((line) => `${line}\n`).join("")).toString("base64"),
  }),
  "agent_desk.changes": ok({ files: [{ path: "a.rs", status: "modified" }], total: 1, cut: false }),
  ...over,
});
const draw = async (plugin) => (await plugin.render({ page: "changes", target })).page;

const STOPPED = {
  agents_accept_leaves_files: /^Nothing was accepted: .*only a link, and its files and commits would stay behind\. The project's Activity names the folder\. .*then accept\.$/mu,
  agents_copy_removing: /^The agent's copy is still being deleted\. Try again in a moment\.$/mu,
};

test("an accept that would leave files behind, or comes while the copy is deleted, says so", async () => {
  for (const [code, words] of Object.entries(STOPPED)) {
    const over = { "agent_desk.accept": refused(code) };
    const plugin = await loadPlugin("changes-ui", fixtures(["@.@@ -1,1 +1,1 @@", "+.new"], over));
    await draw(plugin);
    await plugin.act("accept:ag-1");
    const fields = (await draw(plugin)).nodes.map((node) => node.component);
    const box = fields.find((found) => found.kind === "field" && found.id.startsWith("message."));
    await plugin.act("send:ag-1", { [box.id]: box.value });
    assert.match(texts(await draw(plugin)).join("\n"), words, code);
  }
});

test("characters that draw a line end or nothing are marked in the diff", async () => {
  const blanks = ["\u2028", "\u2029", "\u3164", "\u2800", "\u034f"];
  const lines = ["@.@@ -1,1 +1,5 @@", ...blanks.map((blank, at) => `+.a${at}${blank}b`)];
  const plugin = await loadPlugin("changes-ui", fixtures(lines));
  const shown = texts(await draw(plugin)).join("\n");
  for (const [at, blank] of blanks.entries()) {
    assert.ok(shown.includes(`a${at}\ufffdb`), `U+${blank.codePointAt(0).toString(16)}`);
    assert.ok(!shown.includes(blank));
  }
});
