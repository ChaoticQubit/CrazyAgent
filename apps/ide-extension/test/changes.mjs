import { host, secrets } from "./host.mjs";
import { editor, load, memento } from "./vscode.mjs";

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
    "ide.change_text": () => ok({ text: "text\n", next: null }),
  }[call.name]?.());
  const before = { ...process.env };
  Object.assign(process.env, peer.env);
  const state = memento();
  let context;
  const close = () => context.subscriptions.splice(0).forEach((one) => one.dispose());
  t.after(() => {
    close();
    process.env = before;
  });
  const start = async () => {
    const stand = editor(given);
    context = { subscriptions: [], secrets: secrets(), workspaceState: state };
    load(stand).activate(context);
    const refresh = () => stand.commands.get("crazyagent.changes.refresh")();
    await refresh();
    const [control] = stand.controls;
    return {
      at, peer, stand, control, refresh, state,
      sent: (name) => peer.calls.filter((call) => call.name === name).map((call) => call.args),
      act: (name, group = control.groups[0]) => stand.commands.get(`crazyagent.changes.${name}`)(group),
      press: ({ command }, keepsFocus = false) => stand.commands.get(command.command)(...command.arguments, keepsFocus),
      reload: () => {
        close();
        return start();
      },
    };
  };
  return start();
}
