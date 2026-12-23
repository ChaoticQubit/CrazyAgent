import assert from "node:assert/strict";
import { setTimeout as pause } from "node:timers/promises";

const POLL_MS = 100;
const WAIT_MAX_MS = 300000;

/**
 * Reads until `done` accepts what was read. Inputs: what is awaited, the read, the test of one
 * reading and the limit in ms. Output: the accepted reading, or a failure naming the last one.
 */
export async function waitUntil(what, read, done, ms) {
  assert.ok(ms > 0 && ms <= WAIT_MAX_MS, `${what}: ${ms} ms`);
  const deadline = Date.now() + ms;
  for (;;) {
    const found = await read();
    if (done(found)) return found;
    assert.ok(Date.now() < deadline, `${what} never came in ${ms} ms: ${JSON.stringify(found)}`);
    await pause(POLL_MS);
  }
}
