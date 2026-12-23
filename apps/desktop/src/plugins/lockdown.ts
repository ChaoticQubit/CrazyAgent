/** The worker globals a plugin never gets: every way to reach the network, storage, or
 * another worker. The worker's own CSP already refuses the network and nested workers; this
 * removal is the second layer. */
export const REMOVED_GLOBALS = Object.freeze([
  "fetch", "XMLHttpRequest", "WebSocket", "WebSocketStream", "EventSource", "WebTransport",
  "importScripts", "indexedDB", "caches", "Worker", "SharedWorker", "BroadcastChannel",
  "StorageManager",
] as const);

/** The `navigator` members a plugin never gets: `storage`, the way to the origin private file
 * system (`getDirectory`) and to `persist` and `estimate`, which the CSP does not cover, and
 * `serviceWorker`, the way to register a worker that outlives the plugin. */
export const REMOVED_NAVIGATOR = Object.freeze(["storage", "serviceWorker"] as const);

/** Removes each name from an object and every object on its prototype chain, then checks none
 * is reachable. Inputs: the object, the names and what the object is called in an error. */
function remove(target: object, names: readonly string[], what: string): void {
  for (const name of names) {
    let holder: object | null = target;
    while (holder !== null) {
      if (Object.hasOwn(holder, name)) Reflect.deleteProperty(holder, name);
      holder = Object.getPrototypeOf(holder);
    }
    if (name in target) throw new Error(`plugin lockdown: ${what}${name} is still reachable`);
  }
}

/** Removes REMOVED_GLOBALS from the worker's global object and REMOVED_NAVIGATOR from its
 * `navigator`, each along its prototype chain, then checks none is reachable. Runs before a
 * plugin module is evaluated, since a plugin worker entry imports this module first. Input:
 * the global object. Output: none. */
export function lockDown(scope: object): void {
  if (Object.isFrozen(scope)) throw new Error("plugin lockdown: the global object is frozen");
  remove(scope, REMOVED_GLOBALS, "");
  const navigator: unknown = Reflect.get(scope, "navigator");
  if (typeof navigator === "object" && navigator !== null) {
    remove(navigator, REMOVED_NAVIGATOR, "navigator.");
  }
}

lockDown(globalThis);
