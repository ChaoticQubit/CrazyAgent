import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";

const WAIT_MS = 30000;
const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/** Starts the local target: an HTTP and WebSocket server on 127.0.0.1 that counts each hit
 * by path. Output: the server, its port and the hit counts. */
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
    const key = String(request.headers["sec-websocket-key"] ?? "");
    const accept = createHash("sha1").update(key + WS_GUID).digest("base64");
    socket.write("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n"
      + `Connection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
    setTimeout(() => socket.destroy(), 2000);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  return { server, port: server.address().port, hits };
}

/** Runs one diagnostic worker in the app's window and returns what it posted. Inputs: the
 * probe name and the target. Output: the posted record, or the error. */
async function diag(which, goal) {
  return globalThis.browser.executeAsync((name, aim, done) => {
    const probes = window.__crazyagentPluginProbes;
    if (probes === undefined) return done({ error: "no probes: not an e2e build" });
    const worker = new Worker(probes[name], { type: "module" });
    const timer = setTimeout(() => done({ error: "no answer in 25 s" }), 25000);
    worker.onmessage = (event) => { clearTimeout(timer); worker.terminate(); done(event.data); };
    worker.onerror = (event) => {
      clearTimeout(timer);
      done({ error: `worker error: ${event.message ?? "none"}` });
    };
    worker.postMessage({ ...aim, probe: new URL(probes.diag, location.href).href });
  }, which, goal);
}

/** Names the hypothesis the evidence fits, per the debug brief's reading table. Inputs: the
 * header worker, the control worker and the hits. Output: the verdict line. */
function verdict(header, control, hits) {
  const policy = String(control.probe_policy ?? "");
  const present = policy.includes("connect-src 'none'");
  const reached = (who) => Object.keys(hits).some((path) => path.endsWith(`/${who}`));
  if (policy.startsWith("read failed")) return `UNREAD: control could not read the header (${policy})`;
  if (!present) return `HEADER ABSENT on the probe URL (${policy}): H2 or H3, sandbox gap`;
  if (reached("control") && !reached("header")) return "H1: header present, control reached, header worker 0 hits";
  if (!reached("control")) return "header present AND control refused: page policy inherited too";
  return "header present but header worker reached: our header does not refuse";
}

describe("plugin worker CSP diagnostic in the real webview", function () {
  this.timeout(WAIT_MS * 4);

  it("collects the diagnostic evidence", async () => {
    await globalThis.browser.waitUntil(
      () => globalThis.browser.execute(() => window.__crazyagentPluginProbes !== undefined),
      { timeout: WAIT_MS, timeoutMsg: "the e2e build exposes its plugin probes" },
    );
    const { server, port, hits } = await target();
    try {
      await globalThis.browser.execute(() => {
        window.__diagPageViolations = [];
        document.addEventListener("securitypolicyviolation", (event) => {
          window.__diagPageViolations.push({ directive: event.effectiveDirective,
            blocked: event.blockedURI, source: event.sourceFile });
        });
      });
      const aim = (who) => ({ http: `http://127.0.0.1:${port}`, ws: `ws://127.0.0.1:${port}`, who });
      const control = await diag("control", aim("control"));
      const header = await diag("diag", aim("header"));
      await new Promise((resolve) => setTimeout(resolve, 1500));
      const page = await globalThis.browser.execute(() => ({
        violations: window.__diagPageViolations, href: location.href,
        user_agent: navigator.userAgent,
      }));
      const evidence = { control, header, hits, page, verdict: verdict(header, control, hits) };
      const text = JSON.stringify(evidence, null, 2);
      console.log(`DIAG-EVIDENCE ${text}`);
      writeFileSync(join(process.env.CRAZYAGENT_DESKTOP_TEST_EVIDENCE, "diag.json"), text);
      assert.equal(control.error, undefined, JSON.stringify(control));
      assert.equal(header.error, undefined, JSON.stringify(header));
    } finally {
      server.close();
    }
  });
});
