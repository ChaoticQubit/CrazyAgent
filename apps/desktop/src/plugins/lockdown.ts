/** The worker globals a plugin never gets: every way to reach the network, storage, or
 * another worker. The worker's own CSP already refuses the network and nested workers; this
 * removal is the second layer. */
export const REMOVED_GLOBALS = Object.freeze([
  "fetch", "XMLHttpRequest", "WebSocket", "WebSocketStream", "EventSource", "WebTransport",
  "importScripts", "indexedDB", "caches", "Worker", "SharedWorker", "BroadcastChannel",
] as const);

/** Removes each name from the worker's global object and every object on its prototype
 * chain, then checks none is reachable. Runs before a plugin module is evaluated, since a
 * plugin worker entry imports this module first. Input: the global object. Output: none. */
export function lockDown(scope: object): void {
  if (Object.isFrozen(scope)) throw new Error("plugin lockdown: the global object is frozen");
  for (const name of REMOVED_GLOBALS) {
    let holder: object | null = scope;
    while (holder !== null) {
      if (Object.hasOwn(holder, name)) Reflect.deleteProperty(holder, name);
      holder = Object.getPrototypeOf(holder);
    }
    if (name in scope) throw new Error(`plugin lockdown: ${name} is still reachable`);
  }
}

lockDown(globalThis);
