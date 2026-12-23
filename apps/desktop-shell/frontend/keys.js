const ACTIONS = Object.freeze(["keys-help", "close"]);

/** Whether a key event holds the app's shortcut key and nothing else: Cmd on a Mac, Ctrl
 * elsewhere, never Alt. Inputs: the event and whether this is a Mac. Output: the answer. */
export function shortcutKey(event, mac) {
  if (event.altKey) return false;
  return mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
}

function bare(event) {
  return !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
}

/** The frame's key table, frozen: each entry is the keys as shown with `Cmd` standing for the
 * shortcut key, what they mean, the action they run and the test an event must pass. Input:
 * whether this is a Mac. Output: the table. */
export function keyTable(mac) {
  const table = [
    { keys: "Cmd+/", meaning: "Keyboard shortcuts", action: "keys-help", test: (event) => shortcutKey(event, mac) && event.key === "/" },
    { keys: "Esc", meaning: "Close a dialog or panel", action: "close", test: (event) => bare(event) && event.key === "Escape" },
  ].map((entry) => Object.freeze(entry));
  for (const entry of table) {
    if (!ACTIONS.includes(entry.action)) throw new Error(`keys invariant: ${entry.action} is a known action`);
  }
  return Object.freeze(table);
}

/** The table as the key hints a plugin's render input carries, with `Cmd` named as this
 * platform's shortcut key. Inputs: the table and the modifier name. Output: the hints. */
export function keyHints(table, modifier) {
  return table.map((entry) => ({ keys: entry.keys.replace(/\bCmd\b/gu, modifier), meaning: entry.meaning }));
}

/** Runs the first entry a trusted key event matches. The event is consumed only when the
 * action reports it handled it. Inputs: the table, the event and the runner of an action,
 * which answers whether it handled it. Output: whether it was handled. */
export function dispatch(table, event, run) {
  if (event.isTrusted !== true) return false;
  const entry = table.find((candidate) => candidate.test(event));
  if (entry === undefined || run(entry.action) !== true) return false;
  event.preventDefault();
  return true;
}
