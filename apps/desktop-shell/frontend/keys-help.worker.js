const REMOVED_GLOBALS = [
  "fetch", "XMLHttpRequest", "WebSocket", "WebSocketStream", "EventSource", "WebTransport",
  "importScripts", "indexedDB", "caches", "Worker", "SharedWorker", "BroadcastChannel",
  "StorageManager",
];
const REMOVED_NAVIGATOR = ["storage"];
const OFFLINE = Object.freeze({
  refused: Object.freeze({ kind: "failed", code: "sdk_transport_failed" }),
});

function remove(target, names, what) {
  for (const name of names) {
    let holder = target;
    while (holder !== null) {
      if (Object.hasOwn(holder, name)) Reflect.deleteProperty(holder, name);
      holder = Object.getPrototypeOf(holder);
    }
    if (name in target) throw new Error(`plugin lockdown: ${what}${name} is still reachable`);
  }
}

const post = self.postMessage.bind(self);
remove(globalThis, REMOVED_GLOBALS, "");
remove(globalThis.navigator, REMOVED_NAVIGATOR, "navigator.");

const host = Object.freeze({
  call: () => Promise.resolve(OFFLINE),
  subscribe: () => () => {},
});
const loaded = import("./keys-help.js");

self.onmessage = (event) => {
  const message = event.data;
  if (message === null || typeof message !== "object" || message.type !== "render") return;
  const call = message.call;
  loaded
    .then((plugin) => plugin.render(host, message.input))
    .then((reply) => post({ type: "rendered", call, reply }))
    .catch(() => post({ type: "failed", call }));
};
