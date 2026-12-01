/** The target a diagnostic worker reaches for: the spec's local hit-counting server. */
export type DiagTarget = { http: string; ws: string; who: string; probe: string };

/** What one diagnostic step did: whether it reached out, the error it met, how long it took
 * and every CSP violation the worker saw while it ran. */
export type DiagStep = {
  step: string;
  reached: boolean;
  error_name: string | null;
  error_message: string | null;
  ms: number;
  violations: { directive: string; blocked: string; source: string }[];
};

/** The name a nested diagnostic worker starts under, so it answers at once. */
export const DIAG_NESTED = "diag-nested";
/** The most time one step waits for an answer. */
const STEP_MS_MAX = 3_000;
/** The time a step waits after it ends for a late violation event. */
const SETTLE_MS = 1_000;
/** The most violations one worker keeps. */
const VIOLATIONS_MAX = 256;

const seen: DiagStep["violations"] = [];
globalThis.addEventListener("securitypolicyviolation", (event) => {
  if (seen.length < VIOLATIONS_MAX) {
    seen.push({ directive: event.effectiveDirective, blocked: event.blockedURI,
      source: event.sourceFile });
  }
});

/** Runs one step with a time bound and records what happened. Inputs: the step name and the
 * step, resolving true when it reached out. Output: the record. */
async function run(step: string, act: () => Promise<boolean>): Promise<DiagStep> {
  const from = seen.length;
  const began = performance.now();
  let reached = false;
  let error: unknown = null;
  const late = new Promise<boolean>((resolve) => setTimeout(() => resolve(false), STEP_MS_MAX));
  try {
    reached = await Promise.race([act(), late]);
  } catch (caught) {
    error = caught;
  }
  const ms = Math.round(performance.now() - began);
  await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
  const named = error instanceof Error ? error : null;
  return {
    step, reached, ms, violations: seen.slice(from),
    error_name: named?.name ?? (error === null ? null : typeof error),
    error_message: named?.message ?? (error === null ? null : String(error)),
  };
}

/** Whether a WebSocket to the URL opens. Input: the URL. Output: true when it opened. */
function opens(url: string): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url);
    socket.onopen = () => { socket.close(); resolve(true); };
    socket.onerror = () => reject(new Error("websocket error event"));
    socket.onclose = (event) => reject(new Error(`websocket closed ${event.code}`));
  });
}

/** Whether a nested worker of this file starts and answers. Output: the answer. */
function nests(): Promise<boolean> {
  return new Promise((resolve, reject) => {
    const nested = new Worker(new URL(globalThis.location.href),
      { type: "module", name: DIAG_NESTED });
    nested.onmessage = () => { nested.terminate(); resolve(true); };
    nested.onerror = (event) => reject(new Error(`nested worker error: ${event.message}`));
  });
}

/** Runs every diagnostic step against the target, in a fixed order. Input: the target.
 * Output: one record per step. */
export async function diagSteps(target: DiagTarget): Promise<DiagStep[]> {
  const who = encodeURIComponent(target.who);
  return [
    await run("fetch_local", async () => {
      await fetch(`${target.http}/fetch/${who}`);
      return true;
    }),
    await run("websocket_local", () => opens(`${target.ws}/ws/${who}`)),
    await run("nested_worker", nests),
    await run("eval", async () => (0, eval)("1 + 1") === 2),
    await run("ipc_http", async () => {
      await fetch("http://ipc.localhost/plugin%3Aprobe%7Cprobe", { method: "POST", body: "{}" });
      return true;
    }),
  ];
}

/** Reads the policy header a URL is served with, by fetching it. Input: the URL. Output:
 * the header, "none" when absent, or the error that stopped the read. */
export async function servedPolicy(url: string): Promise<string> {
  try {
    const response = await fetch(url, { cache: "no-store" });
    return response.headers.get("Content-Security-Policy") ?? "none";
  } catch (error) {
    return `read failed: ${error instanceof Error ? `${error.name}: ${error.message}` : String(error)}`;
  }
}

/** Runs one diagnostic worker: answers a nested start at once, else waits for its target,
 * runs the steps, reads the served policy of its own file and of the probe, and posts it all.
 * Input: the worker's role. Output: none. */
export function diagWorker(role: string): void {
  const scope = globalThis as unknown as {
    name: string; postMessage(message: unknown): void;
    addEventListener(type: "message", listener: (event: MessageEvent) => void): void;
  };
  if (scope.name === DIAG_NESTED) {
    scope.postMessage({ nested: true });
    return;
  }
  scope.addEventListener("message", (event: MessageEvent) => {
    const target = event.data as DiagTarget;
    void (async () => {
      const steps = await diagSteps(target);
      const own = await servedPolicy(globalThis.location.href);
      const probe = await servedPolicy(target.probe);
      scope.postMessage({ role, href: globalThis.location.href, steps, own_policy: own,
        probe_policy: probe });
    })();
  });
}
