import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { openPlugin } = await import(new URL("plugin.js", FRONTEND).href);
const { checkInput } = await import(new URL("sdk/ui.js", FRONTEND).href);

test("every render input the runner posts passes the SDK input checker", () => {
  const posted = [];
  const worker = { postMessage: (message) => posted.push(structuredClone(message)), terminate() {} };
  const timers = { set: () => 0, clear() {} };
  const opening = { title: "T", modifier: "Cmd", name: "demo", start: () => worker, timers, show() {} };
  const handle = openPlugin(opening, []);
  worker.onmessage({ data: { type: "rendered", call: 0, reply: { page: { root: 0, nodes: [{ component: { kind: "dialog", title: "T" }, children: [] }] }, kinds: [] } } });
  assert.equal(handle.render([]), true);
  const renders = posted.filter((message) => message.type === "render");
  assert.equal(renders.length, 2);
  for (const message of renders) assert.equal(checkInput(message.input), null);
});
