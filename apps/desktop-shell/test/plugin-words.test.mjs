import assert from "node:assert/strict";
import test from "node:test";
import { words as agentWords } from "../../../plugins/t3/agents-ui/src/words.ts";
import { planLine } from "../../../plugins/t3/models-ui/src/choice.ts";
import { ago, settledNote } from "../../../plugins/t3/questions-ui/src/words.ts";
import { loadPlugin, ok } from "./fake-host.mjs";

test("how long ago reads in minutes, hours, yesterday and days", () => {
  const minute = 60_000;
  const cases = [
    [-5, "Just now"], [0, "Just now"], [0.99, "Just now"], [1, "1 min ago"], [59.9, "59 min ago"],
    [60, "1 h ago"], [1439, "23 h ago"], [1440, "Yesterday"], [2879, "Yesterday"], [2880, "2 days ago"],
  ];
  for (const [minutes, words] of cases) assert.equal(ago(0, minutes * minute), words, String(minutes));
});

test("a graph copy that stays is only ever deleted from the agent's copy", () => {
  const advice = "Delete the graphify-out folder in the agent's copy, then start the agent again.";
  const said = agentWords({ kind: "rejected", code: "agents_graph_copy_stays" });
  assert.ok(said.endsWith(advice), said);
  assert.match(said, /may list a folder that's now hidden/u);
  assert.doesNotMatch(said, /\brename|\bmove\b|new agent/iu);
});

test("what the owner is told after settling depends on who asked", () => {
  const sent = "Answered. The agent that asked gets your answer once.";
  const told = "Dismissed. The agent that asked is told once.";
  assert.equal(settledNote("answered", "terminal:a"), sent);
  assert.equal(settledNote("dismissed", "terminal:a"), "Dismissed. Nothing is sent to the agent's terminal.");
  assert.equal(settledNote("answered", "engine"), "Answered. The project's master gets your answer once, if its conversation has room.");
  assert.equal(settledNote("dismissed", "engine:x:y"), "Dismissed. The project's master is told once, if its conversation has room.");
  assert.equal(settledNote("answered", "constructor"), sent);
  assert.equal(settledNote("dismissed", ""), told);
});

test("a plan reads as its rank, the week it keeps and where it is used", () => {
  const plan = { pin: null, rank: null, reserve_percent: 0 };
  assert.equal(planLine(plan), "No rank, used to 100%");
  assert.equal(planLine({ ...plan, rank: 0, reserve_percent: 20 }), "Rank 0, keeps 20% of its week");
  assert.equal(planLine({ ...plan, pin: "use_last" }), "No rank, used to 100%, used last");
  assert.equal(planLine({ ...plan, rank: 2, pin: "never_use" }), "Never used");
});

test("typed hours are up to three digits from 1 to 168, spaces around them aside", async () => {
  const quit = { on_quit: "keep_running", left_running: "after_hours", hours: 24 };
  const cases = [[" 8 ", 8], ["008", 8], ["168", 168], ["1", 1], ["0008", null], ["+8", null], ["1e2", null], ["8 8", null]];
  for (const [typed, hours] of cases) {
    const plugin = await loadPlugin("settings-ui", { "settings.quit": ok(quit), "app_settings.save_quit": ok(null) });
    await plugin.render({ page: "quit" });
    await plugin.act("quit:save", { on_quit: "stop", left_running: "after_hours", hours: typed });
    const saved = plugin.calls.find(([name]) => name === "app_settings.save_quit");
    assert.equal(saved?.[1].settings.hours ?? null, hours, JSON.stringify(typed));
  }
});
