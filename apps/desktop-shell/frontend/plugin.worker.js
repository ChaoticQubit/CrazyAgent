const REMOVED_GLOBALS = [
  "fetch", "XMLHttpRequest", "WebSocket", "WebSocketStream", "EventSource", "WebTransport",
  "importScripts", "indexedDB", "caches", "Worker", "SharedWorker", "BroadcastChannel",
  "StorageManager",
];
const REMOVED_NAVIGATOR = ["storage", "serviceWorker"];
const PENDING_CALLS_MAX = 256;
const NAME = /^[a-z0-9-]{1,64}$/u;

/** Removes each name from an object and every object on its prototype chain, then checks none
 * is reachable. Inputs: the object, the names and what the object is called in an error. */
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
const name = self.name;
remove(globalThis, REMOVED_GLOBALS, "");
remove(globalThis.navigator, REMOVED_NAVIGATOR, "navigator.");

const ENDED = Object.freeze({ refused: Object.freeze({ kind: "failed", code: "sdk_call_ended" }) });
const waiting = new Map();
let next = 0;

/** The host object of one render or act, bound to its call number. Closing it answers its
 * waiting calls and every later one with `sdk_call_ended`, and nothing more is posted.
 * Input: the call number. Output: the host and close. */
function hostFor(call) {
  const mine = new Set();
  let open = true;
  const host = Object.freeze({
    call(capability, input) {
      if (!open) return Promise.resolve(ENDED);
      if (waiting.size >= PENDING_CALLS_MAX) return Promise.reject(new RangeError("host calls"));
      const id = next;
      next += 1;
      return new Promise((resolve) => {
        waiting.set(id, resolve);
        mine.add(id);
        post({ type: "host_call", id, call, capability, input });
      });
    },
    subscribe: () => () => {},
  });
  const close = () => {
    open = false;
    for (const id of mine) {
      waiting.get(id)?.(ENDED);
      waiting.delete(id);
    }
    mine.clear();
  };
  return { host, close };
}

/** Loads the named plugin once: the name must be a bundle name and listed in the generated
 * index, and only then is its module imported. Output: a promise of the module. */
async function load() {
  if (!NAME.test(name)) throw new Error("plugin name");
  const { PLUGINS } = await import("./plugins/index.js");
  if (!Array.isArray(PLUGINS) || !PLUGINS.includes(name)) throw new Error("plugin not listed");
  const plugin = await import(`./plugins/${name}.js`);
  if (typeof plugin.render !== "function") throw new Error("a UI plugin exports render");
  return plugin;
}

const loaded = load();
loaded.catch(() => {});

const isCall = (value) => Number.isSafeInteger(value) && value >= 0;
const isRecord = (value) => value !== null && typeof value === "object" && !Array.isArray(value);

/** A value as its JSON form: a named key on an array and an undefined key are dropped, shared
 * values are expanded. A value JSON cannot encode throws; undefined stays undefined. Input: the
 * value. Output: the copy. */
function asJson(value) {
  const text = JSON.stringify(value);
  return text === undefined ? undefined : JSON.parse(text);
}

function run(call, entry, render) {
  const { host, close } = hostFor(call);
  loaded
    .then((plugin) => entry(plugin, host))
    .then((reply) => {
      close();
      post(render ? { type: "rendered", call, reply: asJson(reply) } : { type: "acted", call });
    })
    .catch(() => {
      close();
      post({ type: "failed", call });
    });
}

self.onmessage = (event) => {
  const message = event.data;
  if (!isRecord(message)) return;
  if (message.type === "host_reply" && Number.isSafeInteger(message.id)) {
    const resolve = waiting.get(message.id);
    waiting.delete(message.id);
    resolve?.(message.reply);
  } else if (message.type === "render" && isCall(message.call)) {
    run(message.call, (plugin, host) => plugin.render(host, message.input), true);
  } else if (
    message.type === "act" && isCall(message.call)
    && typeof message.id === "string" && isRecord(message.inputs)
  ) {
    const input = { id: message.id, inputs: message.inputs };
    const entry = (plugin, host) => (
      typeof plugin.act === "function" ? plugin.act(host, input) : Promise.reject(new Error("no act"))
    );
    run(message.call, entry, false);
  }
};
