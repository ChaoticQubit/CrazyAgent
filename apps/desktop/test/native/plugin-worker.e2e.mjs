import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:http";

const PROBE_MS = 20000;
const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const CONTROL = "control";
const CSP = "csp";
const LOCKED = "locked";

/** The worker policy as the Rust handler serves it, read from its source so the two never
 * drift. Output: the policy text. */
function workerPolicy() {
  const file = new URL("../../src-tauri/src/app_window.rs", import.meta.url);
  const source = readFileSync(file, "utf8");
  const found = /pub const PLUGIN_WORKER_CSP: &str =\s*"([^"]+)";/.exec(source);
  assert.notEqual(found, null, "app_window.rs defines PLUGIN_WORKER_CSP");
  assert.match(found[1], /connect-src 'none'/);
  return found[1];
}

/** Starts the local target: HTTP and WebSocket on 127.0.0.1 counting each hit by path, so a
 * reach is positive evidence with no runner network involved. Output: the server, its URLs
 * and the hit counts. */
async function target() {
  const hits = {};
  const count = (path) => { hits[path] = (hits[path] ?? 0) + 1; };
  const server = createServer((request, response) => {
    count(`http ${request.url}`);
    response.writeHead(200, { "Access-Control-Allow-Origin": "*", "Content-Type": "text/plain" });
    response.end("hit");
  });
  server.on("upgrade", (request, socket) => {
    count(`ws ${request.url}`);
    const accept = createHash("sha1")
      .update(String(request.headers["sec-websocket-key"] ?? "") + WS_GUID).digest("base64");
    socket.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n"
      + `Connection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    setTimeout(() => socket.destroy(), 2000);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = server.address().port;
  assert.ok(port > 0);
  return { server, hits, http: `http://127.0.0.1:${port}`, ws: `ws://127.0.0.1:${port}` };
}

/** Starts one e2e probe worker in the app's own window, sends its target and returns what it
 * posted. The app must be built with `vite build --mode e2e`, which alone ships the probes.
 * Inputs: which probe and the start message. Output: the findings. */
async function probe(which, start) {
  const answer = await globalThis.browser.executeAsync((name, begin, done) => {
    const probes = window.__crazyagentPluginProbes;
    if (probes === undefined) return done({ error: "no probes: not an e2e build" });
    const worker = new Worker(probes[name], { type: "module" });
    const timer = setTimeout(() => done({ error: "no answer in 18 s" }), 18000);
    worker.onmessage = (event) => { clearTimeout(timer); worker.terminate(); done(event.data); };
    worker.onerror = (event) => {
      clearTimeout(timer);
      done({ error: String(event.message ?? "worker error") });
    };
    const policyOf = new URL(probes.csp, location.href).href;
    worker.postMessage({ ...begin, who: name, policy_of: policyOf });
  }, which, start);
  assert.equal(answer.error, undefined, JSON.stringify(answer));
  assert.equal(answer.probe, which);
  return answer;
}

/** The hits the server counted for one probe on one kind of request. Inputs: the hits,
 * the kind ("http /fetch" or "ws /ws") and the probe. Output: the count. */
function hitsOf(hits, kind, who) {
  const count = hits[`${kind}/${who}`] ?? 0;
  assert.ok(Number.isInteger(count) && count >= 0);
  return count;
}

/** Asserts the positive differential for one way out: the no-policy control reached it,
 * so the probe and the server are alive, and the policy worker was refused. Inputs: the
 * three findings, the step, the server count of each when the step hits it, and the refusal
 * class, which reads the same for a thrown error and an error event. Output: none. */
function differential(all, stepName, counted, refusal) {
  const control = all.control.found[stepName];
  const csp = all.csp.found[stepName];
  assert.equal(all.control.probe_policy, all.policy, "the CSP probe is served the worker policy");
  assert.equal(all.control.own_policy, "none", "the control runs with no worker policy");
  assert.equal(control.outcome, "reached", `control must reach: ${JSON.stringify(control)}`);
  if (counted) assert.ok(counted(CONTROL) >= 1, "the server saw the control");
  assert.equal(csp.outcome, "refused", JSON.stringify(csp));
  assert.equal(csp.refusal, refusal, JSON.stringify(csp));
  if (counted) assert.equal(counted(CSP), 0, "the server never saw the policy worker");
  assert.equal(all.locked.found[stepName].outcome, "refused-by-lockdown");
  if (counted) assert.equal(counted(LOCKED), 0, "the server never saw the locked worker");
}

describe("plugin worker isolation in the real webview", function () {
  this.timeout(PROBE_MS * 6);
  const all = { policy: workerPolicy() };
  let local;

  before(async () => {
    await globalThis.browser.waitUntil(
      () => globalThis.browser.execute(() => window.__crazyagentPluginProbes !== undefined),
      { timeout: PROBE_MS, timeoutMsg: "the e2e build exposes its plugin probes" },
    );
    local = await target();
    const start = { http: local.http, ws: local.ws };
    all.control = await probe(CONTROL, start);
    all.csp = await probe(CSP, start);
    all.locked = await probe(LOCKED, start);
    console.log(`PLUGIN-WORKER-EVIDENCE ${JSON.stringify({ ...all, hits: local.hits })}`);
  });

  after(() => local?.server.close());

  it("a_plugin_has_no_tauri_global", () => {
    assert.equal(all.csp.found.tauri_global, false);
    assert.equal(all.locked.found.tauri_global, false);
  });

  it("a_plugin_worker_cannot_invoke_a_tauri_command_by_its_scheme", () => {
    const control = all.control.found.ipc_scheme;
    const csp = all.csp.found.ipc_scheme;
    assert.equal(control.outcome, "reached", `control must reach: ${JSON.stringify(control)}`);
    assert.equal(all.control.probe_policy, all.policy, "the CSP probe is served the worker policy");
    assert.equal(csp.outcome, "refused", JSON.stringify(csp));
    assert.equal(csp.refusal, "network", JSON.stringify(csp));
    assert.equal(all.locked.found.ipc_scheme.outcome, "refused-by-lockdown");
  });

  it("a_plugin_worker_cannot_fetch_the_network", () => {
    differential(all, "fetch_local", (who) => hitsOf(local.hits, "http /fetch", who), "network");
  });

  it("a_plugin_worker_cannot_open_a_websocket", () => {
    differential(all, "websocket_local", (who) => hitsOf(local.hits, "ws /ws", who),
      "security");
  });

  it("a_plugin_worker_cannot_eval", () => {
    assert.equal(all.control.found.eval.outcome, "reached", "the control evaluates a string");
    assert.equal(all.control.found.function.outcome, "reached", "the control builds a function");
    for (const found of [all.csp.found, all.locked.found]) {
      assert.equal(found.eval.error_name, "EvalError", JSON.stringify(found.eval));
      assert.equal(found.function.error_name, "EvalError", JSON.stringify(found.function));
    }
  });

  it("a_plugin_worker_cannot_start_a_nested_worker", () => {
    differential(all, "nested_worker", null, "security");
  });

  it("the_removal_step_leaves_no_network_storage_or_worker_global", () => {
    assert.deepEqual(all.locked.left, []);
  });

  it("a_locked_plugin_worker_cannot_reach_navigator_storage", () => {
    assert.equal(all.locked.found.storage.navigator_storage, false);
    assert.equal(all.locked.found.storage.storage_manager, false);
  });

  it("a_locked_plugin_worker_cannot_reach_the_origin_private_file_system", () => {
    assert.equal(all.locked.found.storage.get_directory, false);
  });

  it("a_locked_plugin_worker_cannot_reach_storage_persist", () => {
    assert.equal(all.locked.found.storage.persist, false);
  });

  it("a_locked_plugin_worker_cannot_reach_storage_estimate", () => {
    assert.equal(all.locked.found.storage.estimate, false);
  });

  it("cmd_slash_opens_the_keys_help_plugin", async () => {
    const mac = process.platform === "darwin";
    await globalThis.browser.keys([mac ? "Meta" : "Control", "/"]);
    const title = await globalThis.browser.$("dialog h2=Keyboard shortcuts");
    await title.waitForDisplayed({ timeout: PROBE_MS });
    const first = await globalThis.browser.$("dialog dl.shortcuts kbd").getText();
    assert.equal(first, mac ? "Cmd+K" : "Ctrl+K");
    await globalThis.browser.keys(["Escape"]);
    await title.waitForDisplayed({ timeout: PROBE_MS, reverse: true });
  });
});
