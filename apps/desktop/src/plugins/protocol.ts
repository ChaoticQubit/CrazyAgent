import type { Wire, WireReply } from "../../../../crates/sdk/ts/src/core.ts";
import type { RenderInput } from "../../../../crates/sdk/ts/src/ui.ts";

/** The longest capability name a plugin may name in one host call. */
export const CAPABILITY_BYTES_MAX = 128;
/** The longest action id the app sends to a plugin's act. */
export const ACTION_ID_BYTES_MAX = 192;

/** A message the app sends a plugin worker: start a render or an act with its call number,
 * or answer one of the worker's host calls. */
export type ToWorker =
  | { readonly type: "render"; readonly call: number; readonly input: RenderInput }
  | {
    readonly type: "act";
    readonly call: number;
    readonly id: string;
    readonly inputs: Readonly<Record<string, string>>;
  }
  | { readonly type: "host_reply"; readonly id: number; readonly reply: WireReply };

/** A message a plugin worker sends the app: a render's reply (checked by the app), an act
 * done, a call that threw, or a host call. Anything else ends the plugin. */
export type FromWorker =
  | { readonly type: "rendered"; readonly call: number; readonly reply: unknown }
  | { readonly type: "acted"; readonly call: number }
  | { readonly type: "failed"; readonly call: number }
  | {
    readonly type: "host_call";
    readonly id: number;
    readonly capability: string;
    readonly input: { readonly [key: string]: Wire };
  };

/** Whether a value is a plain object: a prototype of `Object.prototype` or none, so a typed
 * array, map or string object is not one. Input: the value. Output: the answer. */
function isPlain(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

/** Whether a value is a plain object with exactly these keys. Inputs: the value and the
 * keys. Output: the answer. */
function exactly(value: unknown, keys: readonly string[]): value is Record<string, unknown> {
  if (!isPlain(value)) return false;
  const own = Object.keys(value);
  return own.length === keys.length && keys.every((key) => Object.hasOwn(value, key));
}

/** Whether a value is a call or host-call number the app could have issued. Input: the
 * value. Output: the answer. */
function isNumber(value: unknown): value is number {
  return Number.isSafeInteger(value) && (value as number) >= 0;
}

/** Reads a worker message into its typed form, or null when it is not one the protocol
 * names. A rendered reply stays unknown here: the host checks it with checkReply. Input:
 * the message data. Output: the message or null. */
export function readFromWorker(data: unknown): FromWorker | null {
  if (exactly(data, ["type", "call", "reply"]) && data.type === "rendered") {
    return isNumber(data.call) ? { type: "rendered", call: data.call, reply: data.reply } : null;
  }
  if (exactly(data, ["type", "call"]) && (data.type === "acted" || data.type === "failed")) {
    return isNumber(data.call) ? { type: data.type, call: data.call } : null;
  }
  if (exactly(data, ["type", "id", "capability", "input"]) && data.type === "host_call") {
    const named = typeof data.capability === "string"
      && data.capability.length > 0
      && new TextEncoder().encode(data.capability).length <= CAPABILITY_BYTES_MAX;
    const input = data.input;
    if (!isNumber(data.id) || !named || !isPlain(input)) return null;
    return {
      type: "host_call",
      id: data.id,
      capability: data.capability as string,
      input: input as { readonly [key: string]: Wire },
    };
  }
  return null;
}
