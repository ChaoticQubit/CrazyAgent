import type { WireReply } from "../../../../crates/sdk/ts/src/core.ts";
import {
  checkInput, checkReply, type Arrows, type CheckedPage, type CheckedReply, type KeyHint,
  type Modifier, type Page, type RenderInput, type Target, PAGE_MAIN,
} from "../../../../crates/sdk/ts/src/ui.ts";
import { ACTION_ID_BYTES_MAX, readFromWorker, type ToWorker } from "./protocol.ts";

/** The most wall-clock time one render or act may take, host calls included. */
export const PLUGIN_WALL_MS_MAX = 2_000;
/** The most host calls one render or act may make. */
export const HOST_CALLS_PER_CALL_MAX = 256;
/** The title the host shows when a plugin's own title cannot be drawn. */
export const PLUGIN_TITLE_FALLBACK = "Plugin";
/** A built plugin worker's file name: `<name>.plugin-worker-<hash>.js`. Only such a file is
 * served with the plugin worker CSP, so the host starts no other. */
export const PLUGIN_WORKER_FILE = /^[a-z0-9-]+\.plugin-worker-[A-Za-z0-9_-]{8,}\.js$/u;
/** The same file in the dev server, before the build names it. Dev only. */
const PLUGIN_WORKER_DEV_FILE = /^[a-z0-9-]+\.plugin-worker\.ts$/u;
/** The answer to every host call while the client has no engine session. */
const OFFLINE: WireReply = Object.freeze({
  refused: Object.freeze({ kind: "failed", code: "sdk_transport_failed" }),
});

/** Why a plugin was stopped. A stopped plugin's worker is ended and runs nothing more. */
export type Stop =
  | { readonly kind: "time" }
  | { readonly kind: "threw" }
  | { readonly kind: "refused"; readonly code: string };

/** What a plugin view shows: its first render running, its checked page, or the load error
 * of a stopped plugin. */
export type PluginState =
  | { readonly kind: "loading"; readonly page: CheckedPage }
  | { readonly kind: "drawn"; readonly reply: CheckedReply }
  | { readonly kind: "stopped"; readonly page: CheckedPage; readonly stop: Stop };

/** The part of a Worker the host uses, so a row can stand in for the webview's Worker. */
export interface WorkerLike {
  postMessage(message: ToWorker): void;
  terminate(): void;
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
  onmessageerror: ((event: MessageEvent) => void) | null;
}

/** The timers the host arms the wall-clock cap with. */
export interface Timers {
  set(run: () => void, ms: number): unknown;
  clear(handle: unknown): void;
}

/** The arrow glyphs the desktop draws, as a plugin's render input carries them. */
export const DESKTOP_ARROWS: Arrows = Object.freeze({
  left: "←", right: "→", up: "↑", down: "↓",
});

/** What opening a plugin needs: its title, its built worker's URL, how to start a worker,
 * the timers, whether this is the dev server, the shortcut key this platform names (Cmd on
 * macOS) and where its state goes. */
export interface Opening {
  readonly title: string;
  readonly modifier: Modifier;
  readonly url: string;
  readonly start: (url: string) => WorkerLike;
  readonly timers: Timers;
  readonly dev: boolean;
  readonly show: (state: PluginState) => void;
}

/** The page a plugin is asked to draw and what it is drawn for. */
export interface Route {
  readonly page: string;
  readonly target: Target;
}

/** The route of a plugin with a single page and no target: its main page. */
export const MAIN_ROUTE: Route = { page: PAGE_MAIN, target: { kind: "none" } };

/** An open plugin: render again, act after an owner input, close. A render or act while
 * another runs is refused (false); a stopped or closed plugin refuses all three. */
export interface PluginHandle {
  render(keys: readonly KeyHint[], route?: Route): boolean;
  act(id: string, inputs: Readonly<Record<string, string>>): boolean;
  close(): void;
}

/** Throws when a host belief is broken. Inputs: the belief and what it says. */
function invariant(condition: boolean, message: string): asserts condition {
  if (!condition) throw new Error(`plugin host invariant: ${message}`);
}

/** The file a request path is served as, exactly as the app's Rust `served_file` reads it:
 * percent-decoded once (an escape that is not two hex digits stays, bad UTF-8 becomes
 * U+FFFD), split on `/` and `\`, the last segment neither empty nor `.`. Input: the path.
 * Output: the file name, empty when there is none. */
export function servedFile(path: string): string {
  const bytes: number[] = [];
  const raw = new TextEncoder().encode(path);
  for (let at = 0; at < raw.length; at += 1) {
    const pair = String.fromCharCode(raw[at + 1] ?? 0, raw[at + 2] ?? 0);
    if (raw[at] === 0x25 && at + 2 < raw.length && /^[0-9A-Fa-f]{2}$/u.test(pair)) {
      bytes.push(Number.parseInt(pair, 16));
      at += 2;
    } else {
      bytes.push(raw[at] as number);
    }
  }
  invariant(bytes.length <= raw.length, "decoding never grows a path");
  const text = new TextDecoder("utf-8", { fatal: false }).decode(new Uint8Array(bytes));
  const segments = text.split(/[/\\]/u).filter((segment) => segment !== "" && segment !== ".");
  return segments[segments.length - 1] ?? "";
}

/** Whether a request path is served as a built plugin worker, the cases the app's Rust
 * `is_plugin_worker` reads too. Input: the path. Output: the answer. */
export function isPluginWorkerPath(path: string): boolean {
  return PLUGIN_WORKER_FILE.test(servedFile(path));
}

/** Whether a URL names a built plugin worker (or, on the dev server only, its source).
 * Inputs: the URL and whether this is the dev server. Output: the answer. */
export function isPluginWorker(url: string, dev: boolean): boolean {
  let path: string;
  try {
    path = new URL(url, "http://plugin.invalid/").pathname;
  } catch {
    return false;
  }
  return isPluginWorkerPath(path) || (dev && PLUGIN_WORKER_DEV_FILE.test(servedFile(path)));
}

/** The title the host draws for a plugin: its own when checkReply passes it in a dialog,
 * else the fixed host title. Input: the title. Output: the title to draw. */
export function pluginTitle(title: string): string {
  const shown = title.length === 0 || hostPage(title, { kind: "loading", text: "Loading" }) === null
    ? PLUGIN_TITLE_FALLBACK
    : title;
  invariant(shown.length > 0, "a drawn plugin title is not empty");
  return shown;
}

/** A dialog under the title holding one component, checked, or null when the title does
 * not pass. Inputs: the title and the component. Output: the checked page or null. */
function hostPage(title: string, component: Page["nodes"][number]["component"]) {
  const verdict = checkReply({
    page: {
      root: 0,
      nodes: [{ component: { kind: "dialog", title }, children: [1] }, { component }],
    },
    kinds: [],
  });
  return verdict.ok ? verdict.reply.page : null;
}

/** The load-error page for a stopped plugin. Inputs: the drawable title and why it stopped.
 * Output: the checked page. */
export function stoppedPage(title: string, stop: Stop): CheckedPage {
  const text = stop.kind === "time"
    ? "This plugin took too long and was stopped."
    : stop.kind === "threw"
      ? "This plugin failed and was stopped."
      : "This plugin's page could not be drawn, so it was stopped.";
  const page = hostPage(title, { kind: "load_error", text });
  invariant(page !== null, "the host's own pages pass checkReply");
  return page;
}

/** Opens a plugin in its own worker and starts its first render with the client's keys.
 * A worker URL that is not a built plugin worker is refused before any worker starts.
 * Inputs: the opening, the keys and the route (the main page by default). Output: the handle. */
export function openPlugin(
  opening: Opening, keys: readonly KeyHint[], route: Route = MAIN_ROUTE,
): PluginHandle {
  const title = pluginTitle(opening.title);
  if (!isPluginWorker(opening.url, opening.dev)) {
    const stop: Stop = { kind: "refused", code: "ui_plugin_worker_name" };
    opening.show({ kind: "stopped", page: stoppedPage(title, stop), stop });
    return { render: () => false, act: () => false, close() {} };
  }
  const worker = opening.start(opening.url);
  const host = new Running(worker, title, opening);
  host.listen();
  const loading = hostPage(title, { kind: "loading", text: "Loading" });
  invariant(loading !== null, "the loading page passes checkReply");
  opening.show({ kind: "loading", page: loading });
  host.render(keys, route);
  return host.handle();
}

/** One running call: its number, whether it renders, its wall-clock timer and how many
 * host calls it made. */
interface Call {
  readonly call: number;
  readonly render: boolean;
  readonly timer: unknown;
  hostCalls: number;
}

/** The app-side state of one open plugin: its worker, the running call if any, and whether
 * it is stopped. Every worker message is read, and every reply checked, before use. */
class Running {
  private call: Call | null = null;
  private next = 0;
  private done = false;
  private readonly worker: WorkerLike;
  private readonly title: string;
  private readonly opening: Opening;

  /** Keeps the worker, the drawable title and the opening. Inputs: those three. */
  constructor(worker: WorkerLike, title: string, opening: Opening) {
    invariant(title.length > 0, "the title is drawable");
    this.worker = worker;
    this.title = title;
    this.opening = opening;
  }

  /** Routes the worker's messages and errors to this host. */
  listen(): void {
    this.worker.onmessage = (event) => this.message(event.data);
    this.worker.onerror = () => this.stop({ kind: "threw" });
    this.worker.onmessageerror = () => this.stop({ kind: "refused", code: "ui_plugin_message" });
  }

  /** The handle the app holds. Output: the handle. */
  handle(): PluginHandle {
    return {
      render: (keys, route) => this.idle() && this.render(keys, route),
      act: (id, inputs) => this.idle() && this.act(id, inputs),
      close: () => this.end(),
    };
  }

  /** Starts a render with the desktop's input, checked first: a refused input stops the
   * plugin before its worker sees it. Inputs: the screen's keys and the route, the main page
   * by default. Output: whether it started. */
  render(keys: readonly KeyHint[], route: Route = MAIN_ROUTE): boolean {
    const input: RenderInput = {
      client: "desktop", keys, arrows: DESKTOP_ARROWS, modifier: this.opening.modifier,
      page: route.page, target: route.target,
    };
    const refused = checkInput(input);
    if (refused !== null) {
      this.stop({ kind: "refused", code: refused });
      return false;
    }
    return this.start({ type: "render", call: this.next, input });
  }

  /** Whether a new call may start: not stopped and none running. Output: the answer. */
  private idle(): boolean {
    return !this.done && this.call === null;
  }

  /** Starts an act unless its id is too long. Inputs: the action id and the input values.
   * Output: whether it started. */
  private act(id: string, inputs: Readonly<Record<string, string>>): boolean {
    if (id.length === 0 || new TextEncoder().encode(id).length > ACTION_ID_BYTES_MAX) return false;
    return this.start({ type: "act", call: this.next, id, inputs: { ...inputs } });
  }

  /** Sends one call and arms its wall-clock cap. Input: the message. Output: true. */
  start(message: Extract<ToWorker, { type: "render" | "act" }>): boolean {
    invariant(this.idle(), "one call at a time");
    invariant(message.call === this.next, "calls are numbered in order");
    this.next += 1;
    const timer = this.opening.timers.set(() => this.stop({ kind: "time" }), PLUGIN_WALL_MS_MAX);
    this.call = { call: message.call, render: message.type === "render", timer, hostCalls: 0 };
    this.worker.postMessage(message);
    return true;
  }

  /** Takes one worker message: an unknown message, one for a call not running, or a
   * reply that fails checkReply ends the plugin. Input: the message data. */
  private message(data: unknown): void {
    if (this.done) return;
    const message = readFromWorker(data);
    const call = this.call;
    if (message === null) return this.stop({ kind: "refused", code: "ui_plugin_message" });
    if (message.type === "host_call") return this.hostCall(message.id);
    if (call === null || message.call !== call.call) {
      return this.stop({ kind: "refused", code: "ui_plugin_message" });
    }
    if (message.type === "failed") return this.stop({ kind: "threw" });
    if (message.type === "acted") {
      const wrong: Stop = { kind: "refused", code: "ui_plugin_message" };
      return call.render ? this.stop(wrong) : this.settle();
    }
    if (!call.render) return this.stop({ kind: "refused", code: "ui_plugin_message" });
    const verdict = checkReply(message.reply);
    if (!verdict.ok) return this.stop({ kind: "refused", code: verdict.code });
    this.settle();
    this.opening.show({ kind: "drawn", reply: verdict.reply });
  }

  /** Answers a host call with the offline refusal, since this client has no engine
   * session. A host call with no call running, or past the per-call budget, ends the
   * plugin. Input: the host call's id. */
  private hostCall(id: number): void {
    const call = this.call;
    if (call === null || call.hostCalls >= HOST_CALLS_PER_CALL_MAX) {
      return this.stop({ kind: "refused", code: "ui_plugin_host_calls" });
    }
    call.hostCalls += 1;
    invariant(call.hostCalls <= HOST_CALLS_PER_CALL_MAX, "host calls stay within budget");
    this.worker.postMessage({ type: "host_reply", id, reply: OFFLINE });
  }

  /** Ends the running call: its timer is cleared and a new call may start. */
  private settle(): void {
    invariant(this.call !== null, "a call is running when it settles");
    this.opening.timers.clear(this.call.timer);
    this.call = null;
  }

  /** Stops the plugin for good: ends its worker and shows its load error. Input: why. */
  private stop(stop: Stop): void {
    if (this.done) return;
    this.end();
    this.opening.show({ kind: "stopped", page: stoppedPage(this.title, stop), stop });
    invariant(this.done && this.call === null, "a stopped plugin runs nothing");
  }

  /** Ends the worker and clears any running call's timer. */
  private end(): void {
    if (this.call !== null) this.opening.timers.clear(this.call.timer);
    this.call = null;
    this.done = true;
    this.worker.onmessage = null;
    this.worker.terminate();
  }
}
