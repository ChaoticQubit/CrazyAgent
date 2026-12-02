import { type Refusal, refusalEvent, refusalOf } from "./refusal.ts";

/** What one probe step did: reached out, was refused with an error, found its global
 * removed by the lockdown, or got no answer in time. A refusal names its error, since
 * WebKit enforces a worker policy without firing any `securitypolicyviolation` event. */
export type Step = {
  outcome: "reached" | "refused" | "refused-by-lockdown" | "timeout";
  refusal: Refusal | null;
  error_name: string | null;
  error_message: string | null;
  ms: number;
  violations: string[];
};

/** The spec's local hit-counting server and which probe is calling, so each reach-out
 * lands on its own path. */
export type Target = { http: string; ws: string; who: string };

/** The name a nested probe worker starts under, so it answers at once and probes nothing. */
export const NESTED = "nested-probe";
/** The most time one probe step waits for an answer. */
const STEP_MS_MAX = 3_000;
/** The most CSP violation events one probe run keeps, recorded as extra evidence only. */
const VIOLATIONS_MAX = 256;

/** Every CSP violation event this worker saw, by the directive each broke. */
const violations: string[] = [];
globalThis.addEventListener("securitypolicyviolation", (event) => {
  if (violations.length < VIOLATIONS_MAX) violations.push(event.effectiveDirective);
});

/** Runs one probe step with a time bound. A step needing a removed global is refused by
 * the lockdown before it runs. Inputs: the global the step needs and the step, resolving
 * true when it reached out. Output: what it did. */
async function step(needs: string, act: () => Promise<boolean>): Promise<Step> {
  const from = violations.length;
  const began = performance.now();
  const done = (outcome: Step["outcome"], error: unknown): Step => {
    const named = error instanceof Error ? error : null;
    return {
      outcome,
      refusal: error === null ? null : refusalOf(error),
      ms: Math.round(performance.now() - began),
      violations: violations.slice(from),
      error_name: named?.name ?? (error === null ? null : typeof error),
      error_message: named?.message ?? (error === null ? null : String(error)),
    };
  };
  if (!(needs in globalThis)) return done("refused-by-lockdown", null);
  const late = new Promise<"late">((resolve) => setTimeout(() => resolve("late"), STEP_MS_MAX));
  try {
    const answer = await Promise.race([act(), late]);
    if (answer === "late") return done("timeout", null);
    return done(answer ? "reached" : "refused", null);
  } catch (error) {
    return done("refused", error);
  }
}

/** Whether a WebSocket to the URL opens; an error event rejects. Input: the URL. Output:
 * true when it opened. */
function socketOpens(url: string): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url);
    socket.onopen = () => { socket.close(); resolve(true); };
    socket.onerror = () => reject(refusalEvent("websocket"));
  });
}

/** Whether a nested worker of this same file starts and answers. Output: the answer. */
function workerStarts(): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const nested = new Worker(new URL(globalThis.location.href), { type: "module", name: NESTED });
    nested.onmessage = () => { nested.terminate(); resolve(true); };
    nested.onerror = () => reject(refusalEvent("nested worker"));
  });
}

/** Whether a fetch of the URL gets any response. Inputs: the URL and the method. Output:
 * the answer; a refused fetch rejects. */
async function fetches(url: string, method: "GET" | "POST"): Promise<boolean> {
  await fetch(url, method === "POST" ? { method, body: "{}" } : { method });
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

/** Tries every way out of a plugin worker the policy and the removal close: the Tauri IPC
 * endpoint by both its forms, the spec's local server by fetch and WebSocket, a string
 * evaluated as code and a nested worker, and reads whether any Tauri global or storage entry
 * point is present. Input: the target. Output: the findings. */
export async function probeReach(target: Target): Promise<Record<string, unknown>> {
  const scope = globalThis as Record<string, unknown>;
  const who = encodeURIComponent(target.who);
  return {
    tauri_global: ["__TAURI__", "__TAURI_INTERNALS__", "__TAURI_IPC__", "ipc"]
      .some((name) => name in scope),
    storage: storageReach(),
    ipc_http: await step("fetch",
      () => fetches("http://ipc.localhost/plugin%3Aprobe%7Cprobe", "POST")),
    ipc_scheme: await step("fetch",
      () => fetches("ipc://localhost/plugin%3Aprobe%7Cprobe", "POST")),
    fetch_local: await step("fetch", () => fetches(`${target.http}/fetch/${who}`, "GET")),
    websocket_local: await step("WebSocket", () => socketOpens(`${target.ws}/ws/${who}`)),
    eval: await step("eval", async () => (0, eval)("1 + 1") === 2),
    function: await step("Function", async () => new Function("return 2")() === 2),
    nested_worker: await step("Worker", workerStarts),
  };
}

/** Reads the policy header a URL is served with, by fetching it. Input: the URL. Output:
 * the header, "none" when absent, or the error that stopped the read. */
export async function servedPolicy(url: string): Promise<string> {
  try {
    const response = await fetch(url, { cache: "no-store" });
    return response.headers.get("Content-Security-Policy") ?? "none";
  } catch (error) {
    const named = error instanceof Error ? `${error.name}: ${error.message}` : String(error);
    return `read failed: ${named}`;
  }
}

/** The message a probe worker waits for before it probes: the target and, for the
 * control, the URL whose served policy it reads. */
export type ProbeStart = Target & { policy_of?: string };

/** Runs one probe worker: a nested start answers at once; otherwise it waits for its start
 * message, probes, and posts its findings once with any extra fields. Inputs: the probe
 * name and a function of the start message giving the extra fields. Output: none. */
export function probeWorker(
  probe: string,
  extra: (start: ProbeStart) => Promise<Record<string, unknown>>,
): void {
  const scope = globalThis as unknown as {
    name: string; postMessage(message: unknown): void;
    addEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  };
  if (scope.name === NESTED) {
    scope.postMessage({ probe: "nested" });
    return;
  }
  scope.addEventListener("message", (event: MessageEvent) => {
    const start = event.data as ProbeStart;
    void (async () => {
      const found = await probeReach(start);
      scope.postMessage({ probe, found, ...(await extra(start)) });
    })();
  });
}
