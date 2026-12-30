import * as vscode from "vscode";
import type { Call } from "./session.js";

const PAUSE_MS = 250;
const AGAIN_MS = 5_000;

/** One thing the host asks of this editor for the owner. */
export interface Asked {
  ask: number;
  kind: string;
  [name: string]: unknown;
}

/** Does one kind of ask. Output: whether it was done. */
export type Doer = (asked: Asked) => Promise<boolean>;

function isAsked(data: unknown): data is Asked {
  const asked = data as Partial<Asked> | null;
  return typeof asked?.ask === "number" && typeof asked.kind === "string";
}

/**
 * Waits for what the host asks of this editor, does it and says whether it was done. The host
 * holds each wait, and one that comes back early is followed by a pause. Inputs: the way to the
 * host, if there is one, and what does each kind. Output: what to dispose.
 */
export function doAsked(call: Call | undefined, doers: ReadonlyMap<string, Doer>): vscode.Disposable[] {
  if (!call) return [];
  let ended = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const does = async (asked: Asked): Promise<void> => {
    const doer = doers.get(asked.kind);
    const done = doer === undefined ? false : await doer(asked).catch(() => false);
    await call("ide.answered", { ask: asked.ask, done });
  };
  const next = async (): Promise<number> => {
    const began = Date.now();
    try {
      const reply = await call("ide.next", {});
      if (reply.kind !== "ok") return AGAIN_MS;
      if (!isAsked(reply.data)) return Date.now() - began < PAUSE_MS ? PAUSE_MS : 0;
      void does(reply.data).catch(() => undefined);
      return 0;
    } catch {
      return AGAIN_MS;
    }
  };
  const listen = async (): Promise<void> => {
    const pause = await next();
    if (!ended) timer = setTimeout(() => void listen(), pause);
  };
  void listen();
  return [
    {
      dispose: () => {
        ended = true;
        clearTimeout(timer);
      },
    },
  ];
}
