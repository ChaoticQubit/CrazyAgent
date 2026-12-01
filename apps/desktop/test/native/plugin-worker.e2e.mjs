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
      assert.notEqual(found.ipc_http, "inconclusive", "a silent probe proves nothing");
      assert.notEqual(found.ipc_scheme, "inconclusive", "a silent probe proves nothing");
    }
    assert.equal(csp.found.ipc_http, "refused-by-csp");
    assert.equal(csp.found.ipc_scheme, "refused-by-csp");
    assert.equal(locked.found.ipc_http, "refused-by-lockdown");
    assert.equal(locked.found.ipc_scheme, "refused-by-lockdown");
  });

  it("a_plugin_has_no_tauri_global", () => {
    assert.equal(csp.found.tauri_global, false);
    assert.equal(locked.found.tauri_global, false);
  });

  it("a_plugin_worker_cannot_fetch_the_network", () => {
    assert.equal(csp.found.network, "refused-by-csp");
    assert.equal(locked.found.network, "refused-by-lockdown");
  });

  it("a_plugin_worker_cannot_open_a_websocket", () => {
    assert.equal(csp.found.websocket, "refused-by-csp");
    assert.equal(locked.found.websocket, "refused-by-lockdown");
  });

  it("a_plugin_worker_cannot_eval", () => {
    for (const found of [csp.found, locked.found]) {
      assert.equal(found.eval, "refused-by-csp");
      assert.equal(found.function, "refused-by-csp");
    }
  });

  it("a_plugin_worker_cannot_start_a_nested_worker", () => {
    assert.equal(csp.found.nested_worker, "refused-by-csp");
    assert.equal(locked.found.nested_worker, "refused-by-lockdown");
  });

  it("the_removal_step_leaves_no_network_storage_or_worker_global", () => {
    assert.deepEqual(locked.left, []);
  });

  it("a_locked_plugin_worker_cannot_reach_navigator_storage", () => {
    assert.equal(locked.found.storage.navigator_storage, false);
    assert.equal(locked.found.storage.storage_manager, false);
  });

  it("a_locked_plugin_worker_cannot_reach_the_origin_private_file_system", () => {
    assert.equal(locked.found.storage.get_directory, false);
  });

  it("a_locked_plugin_worker_cannot_reach_storage_persist", () => {
    assert.equal(locked.found.storage.persist, false);
  });

  it("a_locked_plugin_worker_cannot_reach_storage_estimate", () => {
    assert.equal(locked.found.storage.estimate, false);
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
