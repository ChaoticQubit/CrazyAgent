/** Throws when a feed belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`frame invariant: ${message}`);
}

/** Keeps which plugins must draw again: the kinds each one's last reply named, the draw it is
 * owed and the news that came while it could not tell. Input: the screen's key hints. Output:
 * reset, drawn, owe, redraw, flush, feed and watches. */
export function createFreshness({ keys }) {
  const records = new WeakMap();
  const of = (plugin) => {
    const record = records.get(plugin) ?? { kinds: [], dirty: false, missed: new Set() };
    records.set(plugin, record);
    return record;
  };

  function redraw(plugin) {
    if (plugin.handle?.render(keys)) return true;
    of(plugin).dirty = true;
    return false;
  }

  return Object.freeze({
    redraw,

    reset(plugin) {
      records.delete(plugin);
    },

    /** Notes the kinds a drawn reply names, and owes a draw for news of one of them that came
     * meanwhile. Inputs: the plugin and the kinds. */
    drawn(plugin, kinds) {
      const record = of(plugin);
      record.kinds = [...kinds];
      if (record.kinds.some((kind) => record.missed.has(kind))) record.dirty = true;
      record.missed.clear();
    },

    owe(plugin) {
      of(plugin).dirty = true;
    },

    /** Draws what a plugin is owed once it can. Input: the plugin. */
    flush(plugin) {
      const record = of(plugin);
      if (record.dirty && plugin.handle !== null && plugin.handle.render(keys)) record.dirty = false;
    },

    /** Draws again each plugin whose last reply named one of these kinds, and only those. A
     * plugin still running a call draws once it settles, and so does one whose first reply or
     * next one names a kind that came meanwhile. Inputs: the plugins and the kind words.
     * Output: how many plugins started a draw. */
    feed(plugins, kinds) {
      invariant(Array.isArray(kinds) && kinds.every((kind) => typeof kind === "string"), "kinds are text");
      const named = new Set(kinds);
      let started = 0;
      for (const plugin of plugins) {
        const record = of(plugin);
        if (record.kinds.some((kind) => named.has(kind))) started += redraw(plugin) ? 1 : 0;
        else if (plugin.last === null || (plugin.handle?.running() ?? null) !== null) named.forEach((kind) => record.missed.add(kind));
      }
      return started;
    },

    /** What a pull asks the host to watch: each plugin name once, with every kind its pages
     * name. Input: the plugins. Output: the watches. */
    watches(plugins) {
      const watched = new Map();
      for (const plugin of plugins) {
        const { kinds } = of(plugin);
        if (kinds.length > 0) watched.set(plugin.name, new Set([...(watched.get(plugin.name) ?? []), ...kinds]));
      }
      return [...watched].map(([plugin, kinds]) => ({ plugin, kinds: [...kinds] }));
    },
  });
}
