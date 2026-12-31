import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import net from "node:net";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { caller, installStandIn, pageLoaded } from "./live/editor-stand-in.mjs";
import { waitUntil } from "./live/wait.mjs";

const ROOT = resolve(import.meta.dirname, "../../..");
const HEAD = 41;
const there = (path) => waitUntil(path, () => existsSync(path), Boolean, 10_000);

/** Whether no process has this id. */
function ended(pid) {
  try { return !process.kill(pid, 0); } catch { return true; }
}

/** A port of this computer that nothing listens on. */
async function freePort() {
  const server = net.createServer();
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  const { port } = server.address();
  await new Promise((done) => server.close(done));
  return port;
}

/** Runs the stand-in's own program beside a small host that answers its bridge. Inputs: the
 * row and what the host does with a call of the run: its name and `say`, which answers it, or
 * ends the connection when given nothing. Output: the server's data folder, its port and its
 * process. */
async function editor(row, asked) {
  const home = mkdtempSync("/tmp/ca-si-");
  const { build } = installStandIn(home, ROOT);
  const [data, socket] = [join(home, "server/server-data"), join(home, "s")];
  mkdirSync(data, { recursive: true });
  writeFileSync(join(home, "capability"), "ab".repeat(32));
  writeFileSync(join(home, "token"), "made-up");
  const clients = new Set();
  const host = net.createServer((client) => {
    let got = Buffer.alloc(0);
    clients.add(client);
    client.on("error", () => {});
    client.on("data", (more) => {
      got = Buffer.concat([got, more]);
      if (got.length < HEAD || got.length < HEAD + got.readUInt32BE(HEAD - 4)) return;
      const { name } = JSON.parse(got.subarray(HEAD));
      const say = (reply) => {
        if (reply === undefined) return client.destroy();
        const body = Buffer.from(JSON.stringify(reply));
        const size = Buffer.alloc(4);
        size.writeUInt32BE(body.length);
        client.end(Buffer.concat([size, body]));
      };
      if (name === "ide.session") say({ kind: "ok", data: { token: "cd".repeat(32) } });
      else if (name === "ide.next") say({ kind: "ok", data: null });
      else asked(name, say);
    });
  });
  await new Promise((done) => host.listen(socket, done));
  const port = await freePort();
  const args = ["--port", port, "--server-data-dir", data, "--connection-token-file", join(home, "token")];
  const env = { CRAZYAGENT_IDE_SOCKET: socket, CRAZYAGENT_IDE_CAPABILITY_FILE: join(home, "capability") };
  const server = spawn("/usr/bin/perl", [join(build, "stand-in.pl"), ...args], { env, stdio: "ignore" });
  row.after(async () => {
    const bridge = existsSync(join(data, "bridge")) && Number(readFileSync(join(data, "bridge"), "utf8"));
    server.kill();
    host.close();
    for (const client of clients) client.destroy();
    if (bridge) await waitUntil("the bridge's end", () => ended(bridge), Boolean, 10_000);
    rmSync(home, { recursive: true, force: true });
  });
  for (const begun of ["pid", "bridge"]) await there(join(data, begun));
  return { data, port, server };
}

const answers = (name, say) => say({ kind: "ok", data: name });
const unix = { skip: process.platform === "win32" && "the stand-in runs on Unix alone" };

test("an editor counts as open only once a view has loaded its page", unix, async (row) => {
  const { data, port } = await editor(row, answers);
  await assert.rejects(pageLoaded(data, 500), /the stand-in editor's page/u);
  await (await fetch(`http://127.0.0.1:${port}/?folder=made-up`)).text();
  await pageLoaded(data, 5_000);
});

test("a page request that its view drops leaves the editor answering", unix, async (row) => {
  const { data, port } = await editor(row, answers);
  for (let each = 0; each < 20; each += 1) {
    const view = net.connect(port, "127.0.0.1");
    await new Promise((done, failed) => view.once("connect", done).once("error", failed));
    view.write("GET /?folder=made-up HTTP/1.1\r\n\r\n");
    view.resetAndDestroy();
  }
  assert.deepEqual(await caller(data)("ide.agents", {}), { kind: "ok", data: "ide.agents" });
});

test("a call to an editor that ended fails at once and says so", unix, async (row) => {
  const { data, server } = await editor(row, answers);
  const call = caller(data);
  await call("ide.agents", {});
  const ended = new Promise((done) => server.once("exit", done));
  server.kill();
  await ended;
  const from = Date.now();
  await assert.rejects(call("ide.agent_message", {}), /ide\.agent_message.*page server \d+ ended/su);
  assert.ok(Date.now() - from < 5_000, `${Date.now() - from} ms`);
});

test("a call nobody answers in time says who took it and who still runs", unix, async (row) => {
  const { data } = await editor(row, () => {});
  await assert.rejects(caller(data, 1_000)("ide.agent_message", {}), /page server \d+ runs.*bridge \d+ runs.*the call was taken/su);
});

test("a call the host drops is no answer", unix, async (row) => {
  const { data } = await editor(row, (_, say) => say());
  await assert.rejects(caller(data)("ide.agent_message", {}), /ended the connection with no answer/u);
});
