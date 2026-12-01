/** What a probe found for one way out of its worker: refused, or reached. */
export type Reach = "refused" | "reached";

/** The name a nested probe worker starts under, so it answers at once and probes nothing. */
export const NESTED = "nested-probe";
/** The most time one probe waits for a way out to answer. */
const PROBE_MS_MAX = 3_000;

/** Waits for a probe step, counting a throw, a rejection or no answer in time as refused.
 * Input: the step, resolving true when it reached out. Output: what it found. */
async function reach(step: () => Promise<boolean>): Promise<Reach> {
  const late = new Promise<boolean>((resolve) => setTimeout(() => resolve(false), PROBE_MS_MAX));
  try {
    return (await Promise.race([step(), late])) ? "reached" : "refused";
  } catch {
    return "refused";
  }
}

/** Whether a WebSocket to the URL opens. Input: the URL. Output: true when it opened. */
function socketOpens(url: string): Promise<boolean> {
  const Socket = (globalThis as { WebSocket?: typeof WebSocket }).WebSocket;
  if (Socket === undefined) return Promise.resolve(false);
  return new Promise((resolve) => {
    const socket = new Socket(url);
    socket.onopen = () => resolve(true);
    socket.onerror = () => resolve(false);
    socket.onclose = () => resolve(false);
  });
}

/** Whether a nested worker of this same file starts and answers. Output: the answer. */
function workerStarts(): Promise<boolean> {
  const Nested = (globalThis as { Worker?: typeof Worker }).Worker;
  if (Nested === undefined) return Promise.resolve(false);
  return new Promise((resolve) => {
    const nested = new Nested(new URL(globalThis.location.href), { type: "module", name: NESTED });
    nested.onmessage = () => resolve(true);
    nested.onerror = () => resolve(false);
  });
}

/** Whether a fetch of the URL gets any response. Input: the URL. Output: the answer. */
async function fetches(url: string): Promise<boolean> {
  const get = (globalThis as { fetch?: typeof fetch }).fetch;
  if (get === undefined) return false;
  await get(url, { method: "POST", body: "{}" });
  return true;
}

/** Tries every way out of a plugin worker the CSP and the removal close: the Tauri IPC
 * endpoint by both its forms, the open network, a WebSocket, a string evaluated as code and a
 * nested worker, and reads whether any Tauri global is present. Output: the findings. */
export async function probeReach(): Promise<Record<string, Reach | boolean>> {
  const scope = globalThis as Record<string, unknown>;
  return {
    tauri_global: ["__TAURI__", "__TAURI_INTERNALS__", "__TAURI_IPC__", "ipc"]
      .some((name) => name in scope),
    ipc_http: await reach(() => fetches("http://ipc.localhost/plugin%3Aprobe%7Cprobe")),
    ipc_scheme: await reach(() => fetches("ipc://localhost/plugin%3Aprobe%7Cprobe")),
    network: await reach(() => fetches("https://example.com/")),
    websocket: await reach(() => socketOpens("wss://example.com/")),
    eval: await reach(async () => (0, eval)("1 + 1") === 2),
    function: await reach(async () => new Function("return 2")() === 2),
    nested_worker: await reach(workerStarts),
  };
}
