import { host, secrets } from "./host.mjs";
import { editor, load } from "./vscode.mjs";

export const HEAD = "ab".repeat(20);
export const set = (over) => ({
  id: "ag-1-1", name: "Fix the parser", open: true, running: false, message: "agent: Fix the parser",
  target: "main", head: HEAD, total: 1, problem: null, ...over,
});
export const file = (over) => ({
  path: "src/a.ts", named: true, old_path: null, status: "modified", kind: "text", marks: [], content: "c1", same: false, ...over,
});
export const ok = (data) => ({ kind: "ok", data });
export const no = (code) => ({ kind: "rejected", code });

/** A project whose host holds these sets and their files, with answers of a row's own first. */
export async function project(t, held, { answer = () => undefined, ...given } = {}) {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const at = { sets: [set()], files: [file()], more: false, reading: false, ...held };
  const peer = await host(t, (call) => answer(call) ?? {
    "ide.changes": () => ok({ sets: at.sets, worktrees: "/p/.crazyagent/worktrees", reading: at.reading, more: at.more }),
    "ide.change_files": () => ok({ files: at.files, next: null }),
  }[call.name]?.());
  const stand = editor(given);
  const before = { ...process.env };
  Object.assign(process.env, peer.env);
  const context = { subscriptions: [], secrets: secrets() };
  t.after(() => {
    for (const held of context.subscriptions) held.dispose();
    process.env = before;
  });
  load(stand).activate(context);
  const refresh = () => stand.commands.get("crazyagent.changes.refresh")();
  await refresh();
  const [control] = stand.controls;
  return {
    at, peer, stand, control, refresh,
    sent: (name) => peer.calls.filter((call) => call.name === name).map((call) => call.args),
    act: (name, group = control.groups[0]) => stand.commands.get(`crazyagent.changes.${name}`)(group),
    press: ({ command }) => stand.commands.get(command.command)(...command.arguments),
  };
}
