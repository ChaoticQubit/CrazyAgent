import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { checkInput } = await import(new URL("sdk/ui.js", FRONTEND).href);

const element = () => ({ append() {}, textContent: "", id: "" });
const settle = async () => {
  for (let turn = 0; turn < 8; turn += 1) await new Promise((resolve) => setImmediate(resolve));
};

/** Runs shell.js against stub browser globals and returns every render message it posts to a
 * worker. Input: none. Output: the posted render messages. */
async function renderedMessages() {
  const posted = [];
  const saved = new Map();
  const stubs = {
    document: { createElement: element, getElementById: element },
    window: { __TAURI__: { core: { invoke: async () => ({ connected: false, failure: null }) } } },
    Worker: class {
      postMessage(message) {
        if (message.type === "render") posted.push(message);
      }
      terminate() {}
    },
    setTimeout: () => 0,
    clearTimeout: () => {},
  };
  for (const [name, value] of Object.entries(stubs)) {
    saved.set(name, Object.getOwnPropertyDescriptor(globalThis, name));
    Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });
  }
  try {
    await import(new URL("shell.js", FRONTEND).href);
    await settle();
  } finally {
    for (const [name, descriptor] of saved) {
      if (descriptor === undefined) delete globalThis[name];
      else Object.defineProperty(globalThis, name, descriptor);
    }
  }
  return posted;
}

test("the render input the shell builds passes the SDK checker and reaches the worker", async () => {
  const posted = await renderedMessages();
  assert.equal(posted.length, 1);
  assert.equal(checkInput(posted[0].input), null);
});
