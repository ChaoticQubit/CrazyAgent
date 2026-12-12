import type { Wire, WireReply } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput } from "../../../../crates/sdk/ts/src/ui.ts";
import type { FromWorker, ToWorker } from "./protocol.ts";

/** The most host calls waiting for their reply inside one worker. */
const PENDING_CALLS_MAX = 256;

/** A render's value in its JSON form, the shape the Rust decoder reads: named keys on an
 * array and undefined keys are dropped, shared values are expanded. A value JSON cannot
 * encode (a BigInt, a cycle) throws; undefined stays undefined. Input: the value. Output: the copy. */
function asJson(value: unknown): unknown {
  const text = JSON.stringify(value) as string | undefined;
  return text === undefined ? undefined : JSON.parse(text);
}

/** What a UI plugin module exports: render, and act if it has actions. */
export interface UiPlugin {
  render(host: PluginHostApi, input: RenderInput): unknown;
  act?(host: PluginHostApi, input: { readonly id: string; readonly inputs: unknown }): unknown;
}

/** The `Host` a plugin gets inside its worker. */
export interface PluginHostApi {
  call(capability: string, input: { readonly [key: string]: Wire }): Promise<WireReply>;
  subscribe(): () => void;
}

/** The worker scope the runtime talks through, captured before the plugin runs. */
interface Scope {
  postMessage(message: FromWorker): void;
  onmessage: ((event: { readonly data: ToWorker }) => void) | null;
}

/** Serves one plugin module inside its worker: answers each render and act from the app
 * with the plugin's result, and forwards the plugin's host calls to the app. The app checks
 * every message it gets. Inputs: the plugin module and the worker scope. Output: none. */
export function serve(plugin: UiPlugin, scope: Scope): void {
  if (typeof plugin.render !== "function") throw new Error("a UI plugin exports render");
  const post = scope.postMessage.bind(scope);
  const waiting = new Map<number, (reply: WireReply) => void>();
  let next = 0;
  const host: PluginHostApi = Object.freeze({
    call(capability: string, input: { readonly [key: string]: Wire }): Promise<WireReply> {
      if (waiting.size >= PENDING_CALLS_MAX) return Promise.reject(new RangeError("host calls"));
      const id = next;
      next += 1;
      return new Promise<WireReply>((resolve) => {
        waiting.set(id, resolve);
        post({ type: "host_call", id, capability, input });
      });
    },
    subscribe(): () => void {
      return () => {};
    },
  });
  const run = (call: number, entry: () => unknown, render: boolean): void => {
    Promise.resolve()
      .then(entry)
      .then((reply) => post(render ? { type: "rendered", call, reply: asJson(reply) } : { type: "acted", call }))
      .catch(() => post({ type: "failed", call }));
  };
  scope.onmessage = (event) => {
    const message = event.data;
    if (message.type === "host_reply") {
      const resolve = waiting.get(message.id);
      waiting.delete(message.id);
      resolve?.(message.reply);
    } else if (message.type === "render") {
      run(message.call, () => plugin.render(host, message.input), true);
    } else {
      const act = plugin.act;
      const input = { id: message.id, inputs: message.inputs };
      const entry = () => (act ? act(host, input) : Promise.reject(new Error("no act")));
      run(message.call, entry, false);
    }
  };
  if (scope.onmessage === null) throw new Error("the runtime listens to the app");
}
