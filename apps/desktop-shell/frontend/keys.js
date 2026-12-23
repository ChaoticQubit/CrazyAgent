const ACTIONS = Object.freeze(["go-to", "keys-help", "new-project", "settings", "history", "tab", "close"]);
const DIGIT = /^[1-9]$/u;
const FIELD_TAGS = new Set(["input", "textarea", "select"]);

/** Whether a key event holds the app's shortcut key and nothing else: Cmd on a Mac, Ctrl
 * elsewhere, never Alt. Inputs: the event and whether this is a Mac. Output: the answer. */
export function shortcutKey(event, mac) {
  if (event.altKey) return false;
  return mac ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
}

/** Whether a key event was typed into a field, whose keys the app leaves alone. */
function typing(event) {
  const target = event.target;
  return FIELD_TAGS.has(target?.tagName?.toLowerCase?.()) || target?.isContentEditable === true;
}

function bare(event) {
  return !event.metaKey && !event.ctrlKey && !event.altKey && !event.shiftKey;
}

/** The frame's key table, frozen: each entry is the keys as shown with `Cmd` standing for the
 * shortcut key, what they mean, the action they run, whether it also runs from a field and
 * the test an event must pass. Input: whether this is a Mac. Output: the table. */
export function keyTable(mac) {
  const chord = (matches) => (event) => shortcutKey(event, mac) && matches(event.key);
  const table = [
    { keys: "Cmd+K", meaning: "Go to anything", action: "go-to", inFields: true, test: chord((key) => key === "k") },
    { keys: "Cmd+/", meaning: "Keyboard shortcuts", action: "keys-help", inFields: true, test: chord((key) => key === "/") },
    { keys: "Cmd+N", meaning: "New project", action: "new-project", inFields: false, test: chord((key) => key === "n") },
    { keys: "Cmd+,", meaning: "Settings", action: "settings", inFields: false, test: chord((key) => key === ",") },
    { keys: "Cmd+[  Cmd+]", meaning: "Back, forward", action: "history", inFields: false, test: chord((key) => key === "[" || key === "]") },
    { keys: "Cmd+1  Cmd+2  ...", meaning: "Project tabs, in the order shown", action: "tab", inFields: false, test: chord((key) => DIGIT.test(key)) },
    { keys: "Esc", meaning: "Close a dialog or panel", action: "close", inFields: true, test: (event) => bare(event) && event.key === "Escape" },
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

/** Runs the first entry a trusted key event matches, unless it was typed into a field the
 * entry leaves alone. The event is consumed only when the action reports it handled it.
 * Inputs: the table, the event and the runner of an action, given the action and the key,
 * which answers whether it handled it. Output: whether it was handled. */
export function dispatch(table, event, run) {
  if (event.isTrusted !== true) return false;
  const entry = table.find((candidate) => candidate.test(event));
  if (entry === undefined || (!entry.inFields && typing(event))) return false;
  if (run(entry.action, event.key) !== true) return false;
  event.preventDefault();
  return true;
}
