import { checkInput, checkReply, ITEMS_MAX, PAGE_MAIN } from "./sdk/ui.js";

export const PLUGIN_WALL_MS_MAX = 8000;
export const PLUGIN_RESTART_WAITS_MS = Object.freeze([1000, 4000, 16_000]);
export const PLUGIN_CALM_MS = 300_000;
export const PLUGIN_UNANSWERED_WAITS_MS = Object.freeze([2000, 5000, 10_000, 20_000, 30_000]);
const UNANSWERED_CODES = new Set(["host_unanswered", "exchange_timed_out"]);
export const HOST_WAIT_MS_MAX = 300_000;
export const HOST_CALLS_PER_CALL_MAX = 256;
export const OWNER_ASKS_PER_CALL_MAX = 4;
export const ACTION_ID_BYTES_MAX = 192;
export const ACTION_INPUTS_MAX = ITEMS_MAX;
export const CAPABILITY_BYTES_MAX = 128;
export const PLUGIN_TITLE_FALLBACK = "Plugin";
export const DESKTOP_ARROWS = Object.freeze({ left: "←", right: "→", up: "↑", down: "↓" });
export const OFFLINE = Object.freeze({
  refused: Object.freeze({ kind: "failed", code: "sdk_transport_failed" }),
});
const NO_TARGET = Object.freeze({ kind: "none" });
const NAME = /^[a-z0-9-]{1,64}$/u;
const INPUT_ID = /^[A-Za-z0-9_.:-]{1,192}$/u;
const encoder = new TextEncoder();

/** Throws when a host belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`plugin host invariant: ${message}`);
}

/** Whether a value is a plain object: a prototype of `Object.prototype` or none, so a typed
 * array, map or string object is not one. Input: the value. Output: the answer. */
function isPlain(value) {
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

/** Whether a value is a plain object with exactly these keys. Inputs: the value and the
 * keys. Output: the answer. */
function exactly(value, keys) {
  if (!isPlain(value)) return false;
  const own = Object.keys(value);
  return own.length === keys.length && keys.every((key) => Object.hasOwn(value, key));
}

const isNumber = (value) => Number.isSafeInteger(value) && value >= 0;

/** Reads a worker message into its typed form, or null when it is not one the protocol
 * names. A rendered reply stays unchecked here. Input: the message data. Output: the
 * message or null. */
export function readFromWorker(data) {
  if (exactly(data, ["type", "call", "reply"]) && data.type === "rendered") {
    return isNumber(data.call) ? { type: "rendered", call: data.call, reply: data.reply } : null;
  }
  if (exactly(data, ["type", "call"]) && (data.type === "acted" || data.type === "failed")) {
    return isNumber(data.call) ? { type: data.type, call: data.call } : null;
  }
  if (exactly(data, ["type", "id", "call", "capability", "input"]) && data.type === "host_call") {
    const named = typeof data.capability === "string"
      && data.capability.length > 0
      && encoder.encode(data.capability).length <= CAPABILITY_BYTES_MAX;
    const input = data.input;
    if (!isNumber(data.id) || !isNumber(data.call) || !named || !isPlain(input)) return null;
    return { type: "host_call", id: data.id, call: data.call, capability: data.capability, input };
  }
  return null;
}

/** A copy of action inputs with own keys, or null when they are not a plain object of at
 * most ACTION_INPUTS_MAX id-named own text values, with no accessor. Input: the inputs.
 * Output: the copy or null. */
function plainInputs(inputs) {
  if (typeof inputs !== "object" || inputs === null || Array.isArray(inputs)) return null;
  const proto = Object.getPrototypeOf(inputs);
  if (proto !== Object.prototype && proto !== null) return null;
  const names = Object.keys(inputs);
  if (names.length > ACTION_INPUTS_MAX) return null;
  const entries = [];
  for (const name of names) {
    const own = Object.getOwnPropertyDescriptor(inputs, name);
    if (!INPUT_ID.test(name) || typeof own.value !== "string") return null;
    entries.push([name, own.value]);
  }
  return Object.fromEntries(entries);
}

/** A heading of the title over one component, checked, or null when the title does not
 * pass. Inputs: the title and the component. Output: the checked page or null. */
function hostPage(title, component) {
  const verdict = checkReply({
    page: {
      root: 0,
      nodes: [
        { component: { kind: "stack", direction: "column", gap: 2 }, children: [1, 2] },
        { component: { kind: "heading", text: title } },
        { component },
      ],
    },
    kinds: [],
  });
  return verdict.ok ? verdict.reply.page : null;
}

/** The title the host draws for a plugin: its own when the checker passes it in a heading,
 * else the fixed host title. Input: the title. Output: the title to draw. */
export function pluginTitle(title) {
  const drawable = title.length > 0 && hostPage(title, { kind: "loading", text: "Loading" }) !== null;
  const shown = drawable ? title : PLUGIN_TITLE_FALLBACK;
  invariant(shown.length > 0, "a drawn plugin title is not empty");
  return shown;
}

/** The load-error page for a stopped plugin. Inputs: the drawable title and why it stopped.
 * Output: the checked page. */
export function stoppedPage(title, stop) {
  const text = stop.kind === "time"
    ? "This plugin took too long and was stopped."
    : stop.kind === "threw"
      ? "This plugin failed and was stopped."
      : "This plugin's page could not be drawn, so it was stopped.";
  const page = hostPage(pluginTitle(title), { kind: "load_error", text });
  invariant(page !== null, "the host's own pages pass the checker");
  return page;
}

/** Opens a plugin in its own worker and starts its first render with the client's keys.
 * A name that is not a bundle name starts no worker. Inputs: the opening (title, modifier,
 * name, start, timers with set, clear and optionally now, show, and optionally restarting, run with the sent inputs before a new worker, page, target, keep, giving the text to hand
 * back to a render, settled, run when an act ends, an
 * answer to host calls giving a promise of the reply and whether an act is uncertain, and
 * uncertain, run for such an act) and the keys. Output: the
 * handle with render and act, each false once the plugin is stopped or busy, running, which names
 * the call it is on, and close. A call stopped for time shows nothing new: after a wait of
 * PLUGIN_RESTART_WAITS_MS a new worker draws with the same keys, an act is raised as uncertain and
 * never sent again, and only the stop after the last wait shows the stopped page. A stopped draw
 * that would have shown a refused change raises it as uncertain too. From a stopped
 * act to the next draw, running answers "act", so no press is kept for later. The waits count
 * again when a call starts PLUGIN_CALM_MS or more after the last time stop. A drawn page one of
 * whose reads the host did not answer in time is drawn again after a wait of
 * PLUGIN_UNANSWERED_WAITS_MS, until a draw has every answer or the waits are used up; an act
 * gives the waits again. */
export function openPlugin(opening, keys) {
  const title = pluginTitle(opening.title);
  if (!NAME.test(opening.name)) {
    const stop = { kind: "refused", code: "ui_plugin_worker_name" };
    opening.show({ kind: "stopped", page: stoppedPage(title, stop), stop });
    return { render: () => false, act: () => false, running: () => null, close() {} };
  }
  const running = new Running(title, opening);
  running.hire();
  const loading = hostPage(title, { kind: "loading", text: "Loading" });
  invariant(loading !== null, "the loading page passes the checker");
  opening.show({ kind: "loading", page: loading });
  running.render(keys);
  return running.handle();
}

/** The app-side state of one open plugin: its worker, the running call if any, and whether
 * it is stopped. Every worker message is read, and every reply checked, before use. */
class Running {
  call = null;
  next = 0;
  done = false;
  keys = null;
  pause = null;
  restarts = 0;
  stoppedAt = null;
  unseen = false;
  owed = false;
  sent = [];
  again = null;
  asked = 0;

  constructor(title, opening) {
    invariant(title.length > 0, "the title is drawable");
    this.title = title;
    this.opening = opening;
  }

  hire() {
    this.worker = this.opening.start(this.opening.name);
    this.worker.onmessage = (event) => this.message(event.data);
    this.worker.onerror = () => this.stop({ kind: "threw" });
    this.worker.onmessageerror = () => this.stop({ kind: "refused", code: "ui_plugin_message" });
  }

  handle() {
    return {
      render: (keys) => this.idle() && this.render(keys),
      act: (id, inputs) => this.idle() && this.act(id, inputs),
      running: () => {
        if (this.call === null && this.pause === null) return null;
        return this.unseen || this.call?.render === false ? "act" : "render";
      },
      close: () => this.end(),
    };
  }

  /** Starts a render with the desktop's input, checked first: a refused input stops the
   * plugin before its worker sees it. Input: the screen's keys. Output: whether it started. */
  render(keys) {
    const input = {
      client: "desktop", keys, arrows: DESKTOP_ARROWS, modifier: this.opening.modifier,
      page: this.opening.page ?? PAGE_MAIN, target: this.opening.target ?? NO_TARGET,
    };
    const refused = checkInput(input);
    if (refused !== null) {
      this.stop({ kind: "refused", code: refused });
      return false;
    }
    const keep = this.opening.keep?.();
    const usable = keep !== undefined && checkInput({ ...input, keep }) === null;
    this.keys = keys;
    return this.start({ type: "render", call: this.next, input: usable ? { ...input, keep } : input });
  }

  idle() {
    return !this.done && this.call === null && this.pause === null;
  }

  /** Starts an act call when the action id and the inputs are what the worker takes: a
   * string id of 1 to ACTION_ID_BYTES_MAX bytes and a plain object of text values. Anything
   * else is refused before a call is numbered or a timer armed. Inputs: the id and the
   * inputs. Output: whether it started. */
  act(id, inputs) {
    if (typeof id !== "string" || id.length === 0 || encoder.encode(id).length > ACTION_ID_BYTES_MAX) {
      return false;
    }
    const plain = plainInputs(inputs);
    if (plain === null) return false;
    this.asked = 0;
    return this.start({ type: "act", call: this.next, id, inputs: plain });
  }

  /** Sends one call and arms its clock. Input: the message. Output: true. */
  start(message) {
    invariant(this.idle(), "one call at a time");
    invariant(message.call === this.next, "calls are numbered in order");
    this.forgetAgain();
    this.next += 1;
    this.call = {
      call: message.call, render: message.type === "render", timer: null, since: 0, ran: 0, waited: 0,
      hostCalls: 0, waiting: 0, asks: 0, asking: 0, began: this.now(), refused: false, failed: false,
      unanswered: false,
      inputs: Object.entries(message.inputs ?? {}),
    };
    this.arm(this.call);
    this.worker.postMessage(message);
    return true;
  }

  now() {
    return this.opening.timers.now?.() ?? performance.now();
  }

  /** Arms the one timer of a call for what it is doing: the plugin's own running time while no
   * host call is out, the wait for the host while one is, and nothing while an owner prompt is
   * open. Both budgets are totals over the whole call. Input: the call. */
  arm(call) {
    call.since = this.now();
    call.timer = null;
    if (call.asking > 0) return;
    const left = call.waiting > 0 ? HOST_WAIT_MS_MAX - call.waited : PLUGIN_WALL_MS_MAX - call.ran;
    call.timer = this.opening.timers.set(() => this.stop({ kind: "time" }), Math.max(0, left));
  }

  /** Charges the time since the last arm to the budget it ran against, applies one change of
   * what the call is doing and arms again. Inputs: the running call and the change. */
  turn(call, change) {
    const spent = Math.max(0, this.now() - call.since);
    if (call.timer !== null) {
      this.opening.timers.clear(call.timer);
      if (call.waiting > 0) call.waited += spent;
      else call.ran += spent;
    }
    change();
    invariant(call.waiting >= 0 && call.asking >= 0, "a wait and a prompt close once");
    this.arm(call);
  }

  /** Takes one worker message: an unknown message, one for a call not running, or a reply
   * that fails the checker ends the plugin. Input: the message data. */
  message(data) {
    if (this.done) return;
    const message = readFromWorker(data);
    const call = this.call;
    if (message === null) return this.stop({ kind: "refused", code: "ui_plugin_message" });
    if (message.type === "host_call") return this.hostCall(message);
    if (call === null || message.call !== call.call) {
      return this.stop({ kind: "refused", code: "ui_plugin_message" });
    }
    if (message.type === "failed") return this.stop({ kind: "threw" });
    if (message.type === "acted") {
      const wrong = { kind: "refused", code: "ui_plugin_message" };
      if (call.render) return this.stop(wrong);
      this.owed ||= call.refused;
      if (call.hostCalls > 0 && !call.failed) this.sent.push(...call.inputs);
      this.settle();
      return this.opening.settled?.();
    }
    if (!call.render) return this.stop({ kind: "refused", code: "ui_plugin_message" });
    const verdict = checkReply(message.reply);
    if (!verdict.ok) return this.stop({ kind: "refused", code: verdict.code });
    this.settle();
    this.unseen = false;
    this.owed = false;
    this.sent = [];
    this.opening.show({ kind: "drawn", reply: verdict.reply });
    if (call.unanswered) this.askAgain();
    else this.asked = 0;
  }

  /** Arms the next draw of a page that is missing an answer, while a wait is left. */
  askAgain() {
    if (this.done || !this.idle() || this.asked >= PLUGIN_UNANSWERED_WAITS_MS.length) return;
    this.again = this.opening.timers.set(() => {
      this.again = null;
      this.asked += 1;
      if (this.idle()) this.render(this.keys);
    }, PLUGIN_UNANSWERED_WAITS_MS[this.asked]);
  }

  forgetAgain() {
    if (this.again !== null) this.opening.timers.clear(this.again);
    this.again = null;
  }

  /** Answers a host call. The phase is the export the runner is running, never a field of
   * the message. With no answerer the reply is the offline refusal. A host call with no call
   * running, past the per-call budget or naming a call that is not running ends the plugin.
   * Input: the host call. */
  hostCall(message) {
    const call = this.call;
    if (call === null || call.hostCalls >= HOST_CALLS_PER_CALL_MAX) {
      return this.stop({ kind: "refused", code: "ui_plugin_host_calls" });
    }
    if (message.call !== call.call) return this.stop({ kind: "refused", code: "ui_plugin_message" });
    call.hostCalls += 1;
    invariant(call.hostCalls <= HOST_CALLS_PER_CALL_MAX, "host calls stay within budget");
    if (!this.opening.answer) return this.reply(message.id, OFFLINE);
    this.turn(call, () => { call.waiting += 1; });
    this.opening.answer(call.render ? "render" : "act", message, () => this.hold(call)).then((answer) => {
      if (answer.uncertain) this.opening.uncertain?.();
      const refusal = answer.reply.refused;
      call.failed ||= refusal !== undefined;
      call.unanswered ||= call.render && UNANSWERED_CODES.has(refusal?.code);
      call.refused ||= refusal !== undefined && refusal.code !== "owner_declined";
      if (this.done || this.call !== call) return;
      this.turn(call, () => { call.waiting -= 1; });
      this.reply(message.id, answer.reply);
    });
  }

  /** Stops the clock of the running call while one owner prompt is open for it. Only the
   * frame calls this, for an ask the shell raised. A call has a fixed number of prompts, so a
   * plugin cannot put its cap off without end. Input: the call. Output: the function that
   * closes the prompt and, after the last one, arms the clock again with what is left; null
   * when the call ended or has no prompt left. */
  hold(call) {
    if (this.done || this.call !== call || call.asks >= OWNER_ASKS_PER_CALL_MAX) return null;
    call.asks += 1;
    this.turn(call, () => { call.asking += 1; });
    return () => {
      invariant(call.asking > 0, "a prompt closes once");
      if (this.done || this.call !== call) return;
      this.turn(call, () => { call.asking -= 1; });
    };
  }

  reply(id, reply) {
    this.worker.postMessage({ type: "host_reply", id, reply });
  }

  settle() {
    invariant(this.call !== null, "a call is running when it settles");
    this.opening.timers.clear(this.call.timer);
    this.call = null;
  }

  /** Ends the worker of a call that took too long and arms the start of the next one, or
   * answers false once the last wait is used up. Output: whether another one starts. */
  rest() {
    invariant(this.call !== null, "only a running call takes too long");
    const now = this.now();
    if (this.stoppedAt !== null && this.call.began - this.stoppedAt >= PLUGIN_CALM_MS) this.restarts = 0;
    if (this.restarts >= PLUGIN_RESTART_WAITS_MS.length) return false;
    const acted = !this.call.render;
    const unshown = acted || this.owed;
    this.owed = false;
    this.opening.restarting?.(this.sent.splice(0));
    this.drop();
    this.pause = this.opening.timers.set(() => {
      this.pause = null;
      this.hire();
      this.render(this.keys);
    }, PLUGIN_RESTART_WAITS_MS[this.restarts]);
    this.restarts += 1;
    this.stoppedAt = now;
    this.unseen ||= acted;
    if (unshown) this.opening.uncertain?.();
    return true;
  }

  /** Stops the plugin: ends its worker and, unless a time stop is started again, shows its load
   * error for good. Input: why. */
  stop(stop) {
    if (this.done || (stop.kind === "time" && this.rest())) return;
    this.end();
    this.opening.show({ kind: "stopped", page: stoppedPage(this.title, stop), stop });
    invariant(this.done && this.call === null, "a stopped plugin runs nothing");
  }

  end() {
    this.done = true;
    this.forgetAgain();
    if (this.pause === null) return this.drop();
    this.opening.timers.clear(this.pause);
    this.pause = null;
  }

  drop() {
    if (this.call !== null) this.opening.timers.clear(this.call.timer);
    this.call = null;
    this.worker.onmessage = null;
    this.worker.onerror = null;
    this.worker.onmessageerror = null;
    this.worker.terminate();
  }
}
