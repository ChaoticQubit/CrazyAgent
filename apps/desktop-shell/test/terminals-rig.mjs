const { createTerminals } = await import("../frontend/terminals.js");

export const settle = () => new Promise((done) => setImmediate(done));

/** The terminals over a box that is always there. `listed` is what the shell already holds, `refuse`
 * the code every opening fails with, `early` what a view says before its opening is answered, `opens`
 * what an opening waits for and `closes` the codes the next closings fail with. */
export function rig({ covered = false, listed = [], refuse = null, early = [], opens = null, closes = [] } = {}) {
  const calls = [];
  const channels = [];
  const box = { rect: [10, 20, 600, 400], viewport: 800, covered, gone: false, shown: 0 };
  let next = 0;
  const terminals = createTerminals({
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "terminal_list") return listed;
      if (command === "terminal_close" && closes.length > 0) throw closes.shift();
      if (command !== "terminal_open") return null;
      for (const event of early.splice(0)) args.events.onmessage(event);
      if (refuse !== null) throw refuse;
      next += 1;
      const view = next;
      await opens?.(args.target);
      return { view, terminal: args.target.terminal ?? args.target.id ?? `shell-${view}` };
    },
    channel: () => {
      const made = { onmessage: null };
      channels.push(made);
      return made;
    },
    measure: () => (box.gone ? null : { rect: box.rect, viewport: box.viewport, covered: box.covered }),
    draw: () => {},
    reveal: () => { box.shown += 1; },
  });
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  const places = (view) => sent("terminal_place").filter((args) => args.view === view);
  return { terminals, calls, channels, box, sent, places };
}
