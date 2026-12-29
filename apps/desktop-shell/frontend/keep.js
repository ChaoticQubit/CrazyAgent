export const KEEP_KEY = "crazyagent.keep";
export const KEPT_MAX = 64;
const ID_MAX = 512;
const RAW_TEXT_MAX = 1024;

const isText = (value, max) => typeof value === "string" && value.length <= max;

function load(storage) {
  try {
    const rows = JSON.parse(storage.getItem(KEEP_KEY));
    if (!Array.isArray(rows)) return new Map();
    const held = rows.filter((row) => Array.isArray(row) && isText(row[0], ID_MAX) && isText(row[1], RAW_TEXT_MAX));
    return new Map(held.slice(-KEPT_MAX).map(([id, text]) => [id, text]));
  } catch {
    return new Map();
  }
}

/** What pages asked the app to remember: at most 64 texts by page id, the one changed longest
 * ago forgotten first, held for this run and written through to storage. A write without text
 * changes nothing and an empty text forgets the page. Input: the storage. Output: read and
 * write. */
export function createKeep(storage) {
  const held = load(storage);
  return {
    read: (id) => held.get(id),
    write(id, text) {
      if (text === undefined || id.length > ID_MAX || held.get(id) === text) return;
      held.delete(id);
      if (text !== "") held.set(id, text);
      while (held.size > KEPT_MAX) held.delete(held.keys().next().value);
      try {
        storage.setItem(KEEP_KEY, JSON.stringify([...held]));
      } catch {
        return;
      }
    },
  };
}
