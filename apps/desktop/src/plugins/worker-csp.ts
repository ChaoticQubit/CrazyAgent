import { isPluginWorker } from "./host.ts";

/** The policy every plugin worker script is served with, the same text as the app's Rust
 * `PLUGIN_WORKER_CSP`; a row reads both and asserts they match. */
export const PLUGIN_WORKER_CSP =
  "default-src 'none'; script-src 'self'; connect-src 'none'; worker-src 'none'; base-uri 'none'";

/** The part of a dev server response the policy middleware writes. */
export type HeaderSink = { setHeader(name: string, value: string): unknown };

/** A Vite dev server middleware that serves each plugin worker source, which the dev build
 * loads in place of the built worker, with the worker policy, as the app's protocol handler
 * does for built workers. Inputs: the request, its response and the next handler. */
export function workerCspMiddleware(
  request: { url?: string },
  response: HeaderSink,
  next: () => void,
): void {
  if (request.url !== undefined && isPluginWorker(request.url, true)) {
    response.setHeader("Content-Security-Policy", PLUGIN_WORKER_CSP);
  }
  next();
}
