import { UNSENT, createAnswers } from "./answers.js";
import { createHeldPicks } from "./held-picks.js";
import { openPlugin } from "./plugin.js";
import { createPresses } from "./press.js";

export const ACT_DWELL_MS = 300;

/** The running plugins of one window, one worker for each plugin, page and project, and what
 * happens to a reply and to a press. Inputs: the document, the timers, the worker starter, the
 * modifier name, the key hints, the session, the ask sheet, the placement table, the kept
 * texts, the freshness and notices, now, at, which gives the open address, changed, run when
 * the folder dialog opens or closes, draw, which puts a state on a page, settled, run when an
 * act ends, and drawn, run after a plugin's reply is on its pages. Output: acquire, release,
 * reopen, all, find, press, deaf and picking. */
export function createPool({ document, timers, start: hire, modifier, keys, session, ask, places, memory, freshness, notices, now, at, changed, draw, settled, drawn }) {
  const plugins = new Map();
  const picks = createHeldPicks();
  const presses = createPresses({ document, timers, plugins: () => plugins.values(), show, now, unsent: (plugin) => notices.say(plugin, UNSENT) });
  const answers = createAnswers({ ask, session, places, at, now, changed, claim: presses.claim });

  function show(plugin, state) {
    if (state.kind === "drawn" && picks.send(plugin)) {
      freshness.owe(plugin);
      return;
    }
    if (state.kind === "drawn" && presses.wait(plugin, state)) return;
    plugin.last = state;
    if (state.kind === "stopped") {
      picks.clear(plugin);
      presses.drop(plugin);
      answers.drop(plugin);
      session?.close(plugin.name, false);
    }
    if (state.kind === "drawn") freshness.drawn(plugin, state.reply.kinds);
    for (const entry of plugin.users) draw(entry, state);
    if (state.kind === "stopped" && plugin.users.size === 0) retire(plugin);
    if (state.kind !== "drawn") return;
    const from = plugin.acted ? presses.takeOrigin(plugin) : null;
    if (plugin.acted) dwell(plugin);
    memory.write(plugin.key, state.reply.keep);
    presses.send(plugin);
    freshness.flush(plugin);
    drawn(plugin, state.reply, from);
  }

  /** Starts or ends the moment a plugin's page hears no press, and forgets an earlier one.
   * Inputs: the plugin and whether it starts. */
  function hush(plugin, starts) {
    if (plugin.quiet !== null) timers.clear(plugin.quiet);
    plugin.quiet = starts ? timers.set(() => { plugin.quiet = null; }, ACT_DWELL_MS) : null;
  }

  /** Drops acts for a moment after the draw that follows a plugin's own act, so a second
   * press never lands on a page the owner has not seen. Input: the plugin. */
  function dwell(plugin) {
    plugin.acted = false;
    hush(plugin, true);
  }

  function actSettled(plugin) {
    settled();
    plugin.acted = true;
    presses.claim(plugin);
    if (!notices.stale(plugin)) freshness.owe(plugin);
    if (picks.send(plugin)) return;
    if (plugin.users.size === 0) retire(plugin);
    else freshness.flush(plugin);
  }

  function unconfirmed(plugin) {
    presses.takeOrigin(plugin);
    presses.drop(plugin);
    notices.unconfirmed(plugin);
  }

  function start(plugin) {
    Object.assign(plugin, { last: null, acted: false });
    hush(plugin, false);
    freshness.reset(plugin);
    picks.clear(plugin);
    presses.reset(plugin);
    notices.thaw(plugin);
    plugin.handle = openPlugin({
      title: plugin.title,
      modifier,
      name: plugin.name,
      page: plugin.page,
      target: plugin.target,
      keep: () => memory.read(plugin.key),
      start: hire,
      timers,
      show: (state) => show(plugin, state),
      restarting: (sent) => plugin.users.forEach((entry) => entry.mount.restarted(sent)),
      settled: () => actSettled(plugin),
      answer: session && ((phase, call, hold) => answers.answered(plugin, session.answer(plugin.name, phase, call), hold)),
      uncertain: () => unconfirmed(plugin),
    }, keys);
  }

  function startOrDrop(plugin) {
    try {
      start(plugin);
    } catch (error) {
      plugins.delete(plugin.key);
      throw error;
    }
  }

  /** Whether another placed page of the same plugin holds a worker. The workers of one plugin
   * share its session, so the session outlives any one of them. Input: a worker's record. */
  function sibling(plugin) {
    return [...plugins.values()].some((other) => other !== plugin && other.name === plugin.name);
  }

  function retire(plugin) {
    if (plugins.get(plugin.key) !== plugin) return;
    plugin.handle?.close();
    plugins.delete(plugin.key);
    answers.drop(plugin);
    if (!sibling(plugin)) session?.close(plugin.name, true);
  }

  return Object.freeze({
    all: () => plugins.values(),
    find: (name, page) => [...plugins.values()].find((plugin) => plugin.name === name && plugin.page === page),
    picking: answers.picking,

    /** Puts a page on the plugin its place names for its target, starting the worker when no
     * other page holds it. Input: the page entry, whose plugin it sets. */
    acquire(entry) {
      const { plugin: name, page, label: title } = entry.place;
      const key = `${name}|${page}|${entry.target.id ?? ""}`;
      let plugin = plugins.get(key);
      const first = plugin === undefined;
      if (first) {
        plugin = { key, name, page, target: entry.target, title, handle: null, users: new Set(), last: null, quiet: null };
        plugins.set(key, plugin);
      }
      plugin.users.add(entry);
      entry.plugin = plugin;
      if (first) startOrDrop(plugin);
      else if (plugin.last !== null) draw(entry, plugin.last);
      notices.show(entry);
    },

    /** Takes a page off its plugin. A plugin no page uses has what it asks the owner declined
     * and is retired, after its held picks are sent. Input: the page entry. */
    release(entry) {
      const { plugin } = entry;
      plugin.users.delete(entry);
      presses.drop(plugin);
      if (plugin.users.size > 0) return;
      answers.drop(plugin);
      if (!picks.waiting(plugin)) retire(plugin);
    },

    reopen(plugin) {
      answers.drop(plugin);
      plugin.handle?.close();
      plugin.handle = null;
      start(plugin);
    },

    /** Whether a press on this plugin's page is dropped unheard. Inputs: the plugin and
     * whether the press is a pick, which is always heard. */
    deaf: (plugin, pick) => (plugin.quiet !== null || presses.late()) && !pick,

    /** Sends a press to its plugin, or keeps it until the plugin can take it. Inputs: the
     * plugin and the press, with id, inputs, whether it is a pick and offered. Output: whether
     * it was taken. */
    press(plugin, { id, inputs, pick, offered }) {
      const from = at();
      if (!pick && presses.hold(plugin, { id, inputs, offered, from, at: now() })) return true;
      const started = plugin.handle?.act(id, inputs) ?? false;
      if (started) presses.began(plugin, from, now());
      const holds = !started && pick && plugin.last?.kind === "drawn";
      if (holds) picks.hold(plugin, id, inputs);
      else if (!started) freshness.flush(plugin);
      return started || holds;
    },
  });
}
