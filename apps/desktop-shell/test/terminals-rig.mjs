const { createTerminals } = await import("../frontend/terminals.js");

export const settle = () => new Promise((done) => setImmediate(done));

/** The terminals over a box that is always there. `listed` is what the shell already holds, `refuse`
 * the code every opening fails with, `early` what a view says before its opening is answered, `opens`
 * what an opening waits for and `closes` the codes the next closings fail with, or what gives each. A
 * terminal that was closed is unknown to an opening, as it is to the service. `drawn` gives the state
 * the box was last told. */
export function rig({ covered = false, listed = [], refuse = null, early = [], opens = null, closes = [] } = {}) {
  const calls = [];
  const channels = [];
  const box = { rect: [10, 20, 600, 400], viewport: 800, covered, gone: false, shown: 0 };
  const closed = new Set();
  let next = 0;
  let drawn = null;
  const terminals = createTerminals({
    invoke: async (command, args) => {
      calls.push([command, args]);
      if (command === "terminal_list") return listed;
      if (command === "terminal_close") {
        closed.add(args.terminal);
        const code = closes.length > 0 ? await closes.shift() : null;
        if (code !== null) throw code;
      }
      if (command !== "terminal_open") return null;
      if (args.target.kind === "open" && closed.has(args.target.terminal)) throw "terminal_unknown";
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
    draw: (state) => { drawn = state; },
    reveal: () => { box.shown += 1; },
  });
  const sent = (command) => calls.filter(([name]) => name === command).map(([, args]) => args);
  const places = (view) => sent("terminal_place").filter((args) => args.view === view);
  return { terminals, calls, channels, box, sent, places, drawn: () => drawn, refuse: (code) => { refuse = code; } };
}
