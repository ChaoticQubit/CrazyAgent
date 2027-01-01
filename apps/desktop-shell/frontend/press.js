export const POINTER_MS_MAX = 1_000;
export const HELD_MS_MAX = 5_000;

function within(node, root) {
  for (let at = node; at !== null && at !== undefined; at = at.parentNode) if (at === root) return true;
  return false;
}

/** Keeps the owner's presses while pages draw. A page is not drawn under the pointer while its
 * button is down, for at most POINTER_MS_MAX, and one press made while the page's plugin draws
 * waits for that draw, then is sent once if the page still offers the same control and it was
 * made at most HELD_MS_MAX ago. A press begins and ends with its pointer or its mouse event,
 * since a web view sends no pointer event while it counts another button as down. It also
 * notes, for each plugin, the press whose act just started. Inputs: the document, the timers,
 * plugins, which lists the open ones, show, which draws a state, now, and unsent, run for a
 * press that got too old. Output: began, claim, takeOrigin, reset, late, wait, hold, send and drop. */
export function createPresses({ document, timers, plugins, show, now, unsent }) {
  const waiting = new Map();
  const held = new Map();
  const started = new WeakMap();
  const origins = new WeakMap();
  let down = null;

  function release() {
    for (const plugin of [...plugins()]) {
      const state = waiting.get(plugin);
      if (waiting.delete(plugin) && plugin.handle?.running() !== "act") show(plugin, state);
    }
  }

  function lift(press) {
    if (down !== press) return;
    timers.clear(press.timer);
    down = null;
    release();
  }

  for (const type of ["pointerdown", "mousedown"]) {
    document.addEventListener?.(type, (event) => {
      if (event.isTrusted !== true || event.button !== 0 || event.ctrlKey) return;
      if (down !== null) timers.clear(down.timer);
      const press = { target: event.target, late: false, over: false, timer: null };
      press.timer = timers.set(() => {
        if (down !== press) return;
        press.over = true;
        release();
      }, POINTER_MS_MAX);
      down = press;
    }, true);
  }
  for (const type of ["pointerup", "pointercancel", "mouseup"]) {
    document.addEventListener?.(type, (event) => {
      const press = down;
      if (event.isTrusted !== true || press === null || (type === "mouseup" && event.button !== 0)) return;
      timers.set(() => lift(press), 0);
    }, true);
  }

  document.addEventListener?.("keydown", (event) => {
    if (event.isTrusted === true && down?.over === true) down = null;
  }, true);

  /** Notes the press whose act just started. Inputs: the plugin, the address it was made at
   * and when it was made. */
  function began(plugin, from, at) {
    origins.set(plugin, from);
    started.set(plugin, { route: from, handle: plugin.handle, at });
  }

  return Object.freeze({
    began,

    /** The press whose act just started, given once. Input: the plugin. Output: its route,
     * handle and time, or null. */
    claim(plugin) {
      const press = started.get(plugin) ?? null;
      started.delete(plugin);
      return press;
    },

    /** The address the owner's last press was made at, given once. Input: the plugin. Output:
     * the address, or null. */
    takeOrigin(plugin) {
      const from = origins.get(plugin) ?? null;
      origins.delete(plugin);
      return from;
    },

    /** Forgets the noted press of a plugin that starts over. Input: the plugin. */
    reset(plugin) {
      started.delete(plugin);
      origins.delete(plugin);
    },

    /** Whether the pointer was held so long that its page was drawn under it. Output: a boolean. */
    late: () => down !== null && down.late,

    /** Puts a drawn state off while the pointer is down on the plugin's page. Inputs: the
     * plugin and the state. Output: whether it waits. */
    wait(plugin, state) {
      waiting.delete(plugin);
      if (down === null || ![...plugin.users].some((entry) => within(down.target, entry.wrap))) return false;
      if (down.over) down.late = true;
      else waiting.set(plugin, state);
      return !down.over;
    },

    /** Takes a press of a plugin that has a draw running or put off. The first press is kept.
     * One made after the owner's own act, before its result shows, is dropped. Inputs: the
     * plugin and the press, with id, inputs, offered, from and at. Output: whether it was taken. */
    hold(plugin, press) {
      if (plugin.last?.kind !== "drawn") return false;
      if (!waiting.has(plugin) && plugin.handle?.running() !== "render") return false;
      if (!plugin.acted && !held.has(plugin)) held.set(plugin, press);
      return true;
    },

    /** Sends the kept press once its page is drawn, or drops it when it is too old or the
     * page no longer offers it. Input: the plugin. */
    send(plugin) {
      const press = held.get(plugin);
      if (press === undefined) return;
      if (now() - press.at > HELD_MS_MAX) {
        held.delete(plugin);
        unsent(plugin);
        return;
      }
      const offered = press.offered();
      if (offered && plugin.handle?.running() === "render") return;
      held.delete(plugin);
      if (offered && plugin.handle?.act(press.id, press.inputs)) began(plugin, press.from, press.at);
    },

    /** Forgets what is kept for a plugin. Input: the plugin. */
    drop(plugin) {
      waiting.delete(plugin);
      held.delete(plugin);
    },
  });
}
