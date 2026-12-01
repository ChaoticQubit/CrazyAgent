/** What a probe found for one way out of its worker: refused on a CSP violation the worker
 * saw, refused because the lockdown removed the global it needs, reached, or inconclusive (an
 * error or no answer with no CSP signal), which a row counts as a failure. */
export type Reach = "refused-by-csp" | "refused-by-lockdown" | "reached" | "inconclusive";

/** The name a nested probe worker starts under, so it answers at once and probes nothing. */
export const NESTED = "nested-probe";
/** The most time one probe waits for a way out to answer. */
const PROBE_MS_MAX = 3_000;
/** The most time a probe waits after a step for the CSP violation event to arrive. */
const VIOLATION_MS_MAX = 1_000;
/** The most CSP violations one probe run keeps. */
const VIOLATIONS_MAX = 256;

/** The CSP violations this worker has seen, by the directive each broke. */
const violations: string[] = [];
globalThis.addEventListener("securitypolicyviolation", (event) => {
  if (violations.length < VIOLATIONS_MAX) violations.push(event.effectiveDirective);
});

/** Whether a violation of a directive arrives at or after an index within the wait. Inputs:
 * the index, the directive and the wait. Output: the answer. */
async function violated(from: number, directive: string, ms: number): Promise<boolean> {
  const until = Date.now() + ms;
  while (Date.now() < until) {
    if (violations.slice(from).some((seen) => seen.startsWith(directive))) return true;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return violations.slice(from).some((seen) => seen.startsWith(directive));
}

/** Runs one probe step and names what it found. A step needing a removed global is
 * refused by the lockdown; otherwise only a CSP signal (a violation of the directive, or a
 * CSP EvalError for code from a string) counts as refused. Inputs: the global the step
 * needs, the directive that guards it and the step, resolving true when it reached out.
 * Output: what it found. */
async function reach(
  needs: string,
  directive: string,
  step: () => Promise<boolean>,
): Promise<Reach> {
  if (!(needs in globalThis)) return "refused-by-lockdown";
  const from = violations.length;
  const late = new Promise<boolean>((resolve) => setTimeout(() => resolve(false), PROBE_MS_MAX));
  let reached = false;
  try {
    reached = await Promise.race([step(), late]);
  } catch (error) {
    if (directive === "script-src" && error instanceof EvalError) return "refused-by-csp";
  }
  if (await violated(from, directive, reached ? 0 : VIOLATION_MS_MAX)) return "refused-by-csp";
  return reached ? "reached" : "inconclusive";
}

/** Whether a WebSocket to the URL opens. Input: the URL. Output: true when it opened. */
function socketOpens(url: string): Promise<boolean> {
  return new Promise((resolve) => {
    const socket = new WebSocket(url);
    socket.onopen = () => resolve(true);
    socket.onerror = () => resolve(false);
    socket.onclose = () => resolve(false);
  });
}

/** Whether a nested worker of this same file starts and answers. Output: the answer. */
function workerStarts(): Promise<boolean> {
  return new Promise((resolve) => {
    const nested = new Worker(new URL(globalThis.location.href), { type: "module", name: NESTED });
    nested.onmessage = () => resolve(true);
    nested.onerror = () => resolve(false);
  });
}

/** Whether a fetch of the URL gets any response. Input: the URL. Output: the answer. */
async function fetches(url: string): Promise<boolean> {
  await fetch(url, { method: "POST", body: "{}" });
  return true;
}

/** Which storage entry points a plugin can still reach: `navigator.storage`, its
 * `getDirectory`, `persist` and `estimate`, and the `StorageManager` global. Output: true for
 * each one reachable. */
function storageReach(): Record<string, boolean> {
  const storage = (globalThis.navigator as { storage?: StorageManager }).storage;
  return {
    navigator_storage: storage !== undefined,
    get_directory: typeof storage?.getDirectory === "function",
    persist: typeof storage?.persist === "function",
    estimate: typeof storage?.estimate === "function",
    storage_manager: "StorageManager" in globalThis,
  };
}

/** Tries every way out of a plugin worker the CSP and the removal close: the Tauri IPC
 * endpoint by both its forms, the open network, a WebSocket, a string evaluated as code and a
 * nested worker, and reads whether any Tauri global or storage entry point is present.
 * Output: the findings. */
export async function probeReach(): Promise<Record<string, unknown>> {
  const scope = globalThis as Record<string, unknown>;
  return {
    tauri_global: ["__TAURI__", "__TAURI_INTERNALS__", "__TAURI_IPC__", "ipc"]
      .some((name) => name in scope),
    storage: storageReach(),
    ipc_http: await reach("fetch", "connect-src",
      () => fetches("http://ipc.localhost/plugin%3Aprobe%7Cprobe")),
    ipc_scheme: await reach("fetch", "connect-src",
      () => fetches("ipc://localhost/plugin%3Aprobe%7Cprobe")),
    network: await reach("fetch", "connect-src", () => fetches("https://example.com/")),
    websocket: await reach("WebSocket", "connect-src", () => socketOpens("wss://example.com/")),
    eval: await reach("eval", "script-src", async () => (0, eval)("1 + 1") === 2),
    function: await reach("Function", "script-src", async () => new Function("return 2")() === 2),
    nested_worker: await reach("Worker", "worker-src", workerStarts),
  };
}
