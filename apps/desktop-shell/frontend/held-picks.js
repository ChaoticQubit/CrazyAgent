/** Keeps the picks each plugin cannot take yet. A control picked again moves behind the
 * others, so the newest inputs are sent last. Output: hold, send, waiting and clear. */
export function createHeldPicks() {
  const held = new WeakMap();
  return Object.freeze({
    hold(plugin, id, inputs) {
      const picks = held.get(plugin) ?? new Map();
      picks.delete(id);
      picks.set(id, inputs);
      held.set(plugin, picks);
    },

    /** Sends the oldest held pick once the plugin can take it. Input: the plugin. Output:
     * whether one started. */
    send(plugin) {
      const [first] = held.get(plugin) ?? [];
      if (first === undefined || !plugin.handle?.act(...first)) return false;
      held.get(plugin).delete(first[0]);
      return true;
    },

    waiting: (plugin) => (held.get(plugin)?.size ?? 0) > 0,

    clear(plugin) {
      held.delete(plugin);
    },
  });
}
