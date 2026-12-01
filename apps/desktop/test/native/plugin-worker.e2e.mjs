import assert from "node:assert/strict";

const PROBE_MS = 20000;

/** Starts one e2e probe worker in the app's own window and returns what it posted. The app
 * must be built with `vite build --mode e2e`, which alone ships the probes. Input: which
 * probe, "csp" (worker CSP only) or "locked" (after the removal step). Output: the findings. */
async function probe(which) {
  const answer = await globalThis.browser.executeAsync((name, done) => {
    const probes = window.__crazyagentPluginProbes;
    if (probes === undefined) return done({ error: "no probes: not an e2e build" });
    const worker = new Worker(probes[name], { type: "module" });
    worker.onmessage = (event) => {
      worker.terminate();
      done(event.data);
    };
    worker.onerror = (event) => done({ error: String(event.message ?? "worker error") });
  }, which);
  assert.equal(answer.error, undefined, JSON.stringify(answer));
  assert.equal(answer.probe, which);
  return answer;
}

describe("plugin worker isolation in the real webview", function () {
  this.timeout(PROBE_MS * 4);
  let csp;
  let locked;

  before(async () => {
    await globalThis.browser.waitUntil(
      () => globalThis.browser.execute(() => window.__crazyagentPluginProbes !== undefined),
      { timeout: PROBE_MS, timeoutMsg: "the e2e build exposes its plugin probes" },
    );
    csp = await probe("csp");
    locked = await probe("locked");
  });

  it("a_plugin_worker_cannot_invoke_any_tauri_command", () => {
    for (const found of [csp.found, locked.found]) {
      assert.equal(found.ipc_http, "refused");
      assert.equal(found.ipc_scheme, "refused");
    }
  });

  it("a_plugin_has_no_tauri_global", () => {
    assert.equal(csp.found.tauri_global, false);
    assert.equal(locked.found.tauri_global, false);
  });

  it("a_plugin_worker_cannot_fetch_the_network", () => {
    assert.equal(csp.found.network, "refused");
    assert.equal(locked.found.network, "refused");
  });

  it("a_plugin_worker_cannot_open_a_websocket", () => {
    assert.equal(csp.found.websocket, "refused");
    assert.equal(locked.found.websocket, "refused");
  });

  it("a_plugin_worker_cannot_eval", () => {
    assert.equal(csp.found.eval, "refused");
    assert.equal(csp.found.function, "refused");
  });

  it("a_plugin_worker_cannot_start_a_nested_worker", () => {
    assert.equal(csp.found.nested_worker, "refused");
    assert.equal(locked.found.nested_worker, "refused");
  });

  it("the_removal_step_leaves_no_network_storage_or_worker_global", () => {
    assert.deepEqual(locked.left, []);
  });
});
