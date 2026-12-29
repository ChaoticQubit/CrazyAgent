import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

export const KEY = "0a".repeat(32);
export const SESSION = "1b".repeat(32);

/**
 * A stand-in for the host's editor socket, framed as the host frames it. Inputs: the test and
 * an answer per call. Output: the two variables the editor starts with, the calls it heard and
 * the key file.
 */
export async function host(t, answer = () => undefined) {
  const folder = mkdtempSync(join(tmpdir(), "ca-h-"));
  const socket = join(folder, "s");
  const key = join(folder, "capability");
  writeFileSync(key, KEY, { mode: 0o600 });
  const calls = [];
  const server = createServer((connection) => {
    let held = Buffer.alloc(0);
    connection.on("data", (chunk) => {
      held = Buffer.concat([held, chunk]);
      if (held.length < 41 || held.length < 41 + held.readUInt32BE(37)) return;
      const call = JSON.parse(held.subarray(41).toString("utf8"));
      const heard = {
        hello: held.subarray(0, 5).toString("latin1"),
        token: held.subarray(5, 37).toString("hex"),
        ...call,
      };
      calls.push(heard);
      const reply = answer(heard) ??
        (call.name === "ide.session" ? { kind: "ok", data: { token: SESSION } } : { kind: "ok", data: [] });
      if (reply === "hang up") return connection.destroy();
      const body = Buffer.from(JSON.stringify(reply));
      const length = Buffer.alloc(4);
      length.writeUInt32BE(body.length);
      connection.end(Buffer.concat([length, body]));
    });
  });
  await new Promise((listening) => server.listen(socket, listening));
  t.after(() => {
    server.close();
    rmSync(folder, { recursive: true, force: true });
  });
  return { env: { CRAZYAGENT_IDE_SOCKET: socket, CRAZYAGENT_IDE_CAPABILITY_FILE: key }, calls, key };
}

/** Secret storage as the editor keeps it, over a plain map. */
export function secrets() {
  const held = new Map();
  return { held, get: async (name) => held.get(name), store: async (name, value) => void held.set(name, value) };
}
