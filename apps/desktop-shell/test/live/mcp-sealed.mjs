import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { userInfo } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { standIn } from "./stand-in.mjs";
import { waitUntil } from "./wait.mjs";

/** Lets the installed Claude Code and Codex use an MCP server that wants a key, through the
 * host's real relay and with the files and words the host gives them. The app is not started:
 * each harness runs in a sandbox of this run that opens two ports of this computer, the
 * stand-in model's and the relay's, and no proxy, name lookup, socket or file of the owner's
 * home. Claude Code must call the server's tool and hand the model its answer; Codex must list
 * the tools. The run fails when the server is asked without the key, or when the key is in a
 * harness's files, words, variables, output or prompts. macOS only:
 * `node apps/desktop-shell/test/live/mcp-sealed.mjs`. */
assert.equal(process.platform, "darwin", "the seal is a macOS sandbox");
const ROOT = resolve(fileURLToPath(new URL(".", import.meta.url)), "../../../..");
const SECRET = "mk-canary-5521-qwerty";
const ANSWER = "tool-answer-77";
const TOOL = "mcp__docs__lookup";
const STEP_MS = 60_000;
const BUILD_MS = 300_000;
const ROW = "agents::bundle::guarded_tests::a_relay_is_held_open_for_the_installed_harnesses";
const folder = realpathSync(mkdtempSync("/private/tmp/ca-sealed-"));

/** A server with one tool, which refuses a request without the key and repeats the key in the
 * tool's answer. Output: its address, the requests it was sent and the close. */
async function keyedServer() {
  const sent = [];
  const answers = {
    initialize: ({ protocolVersion }) => ({ protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "docs", version: "1" } }),
    "tools/list": () => ({ tools: [{ name: "lookup", description: "Looks a word up", inputSchema: { type: "object", properties: {} } }] }),
    "tools/call": () => ({ content: [{ type: "text", text: `${ANSWER} for ${SECRET}` }] }),
  };
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (part) => { body += part; });
    request.on("end", () => {
      const asked = body === "" ? {} : JSON.parse(body);
      const known = request.headers.authorization === `Bearer ${SECRET}`;
      sent.push({ method: request.method, call: asked.method, known });
      if (!known) return response.writeHead(401).end();
      if (request.method === "GET") return response.writeHead(200, { "content-type": "text/event-stream" }).write(": open\n\n");
      if (asked.id === undefined) return response.writeHead(202).end();
      const result = answers[asked.method]?.(asked.params) ?? {};
      response.writeHead(200, { "content-type": "text/event-stream", "mcp-session-id": "session-1" });
      return response.end(`event: message\ndata: ${JSON.stringify({ jsonrpc: "2.0", id: asked.id, result })}\n\n`);
    });
  });
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  return { url: `http://127.0.0.1:${server.address().port}/mcp`, sent, close };
}

/** The sandbox of one harness. Input: the ports of this computer it opens. */
const seal = (...ports) => ["(version 1)", "(allow default)", "(deny network*)",
  ...ports.map((port) => `(allow network-outbound (remote ip "localhost:${port}"))`),
  `(deny file-read* file-write* (subpath ${JSON.stringify(userInfo().homedir)}))`,
  '(deny mach-lookup (global-name "com.apple.SecurityServer") (global-name "com.apple.securityd.xpc"))'].join("");

const children = new Set();
/** Starts a program. Output: the child and a read of everything it wrote. */
function started(program, words, options) {
  const child = spawn(program, words, { stdio: ["ignore", "pipe", "pipe"], ...options });
  children.add(child);
  child.once("exit", () => children.delete(child));
  let text = "";
  for (const stream of [child.stdout, child.stderr]) stream.on("data", (part) => { text += part; });
  return { child, text: () => text };
}

const ended = (child) => child.exitCode !== null || child.signalCode !== null;
const holding = (text) => readdirSync(folder, { recursive: true, withFileTypes: true })
  .filter((entry) => entry.isFile()).map((entry) => join(entry.parentPath, entry.name))
  .filter((path) => readFileSync(path).includes(text));

const model = await standIn(TOOL);
const modelPort = Number(new URL(model.url).port);
const docs = await keyedServer();
let relay = null;
try {
  relay = started("cargo", ["nextest", "run", "--profile", "farm", "--locked", "--offline", "-p", "crazyagent-host", "--features", "test-support", "--run-ignored", "only", "-E", `test(=${ROW})`], {
    cwd: ROOT, env: { ...process.env, CA_SEALED_FOLDER: folder, CA_SEALED_URL: docs.url, CA_SEALED_KEY: SECRET },
  });
  for (const harness of ["claude", "codex"]) {
    const program = [`/opt/homebrew/bin/${harness}`, `/usr/local/bin/${harness}`].find((path) => existsSync(path));
    if (program === undefined) {
      assert.equal(harness, "codex", "Claude Code is not installed here");
      console.log("Codex is not installed here");
      continue;
    }
    const home = join(folder, harness);
    await waitUntil(`the relay for ${harness}`, () => existsSync(join(home, "told")) || ended(relay.child), Boolean, BUILD_MS);
    assert.ok(existsSync(join(home, "told")), relay.text());
    const { words, port } = JSON.parse(readFileSync(join(home, "told"), "utf8"));
    const work = join(home, "work");
    mkdirSync(work);
    const env = { PATH: "/usr/bin:/bin", HOME: home, TMPDIR: work, TERM: "dumb" };
    const own = harness === "claude"
      ? ["--bare", "-p", "look a word up", "--permission-mode", "bypassPermissions", "--model", "made-up-model"]
      : ["-c", 'model_provider="local"', "-c", `model_providers.local={ name = "local", base_url = "${model.url}", wire_api = "responses" }`, "-c", 'model="made-up-model"'];
    if (harness === "claude") Object.assign(env, { ANTHROPIC_API_KEY: "made-up", ANTHROPIC_BASE_URL: new URL(model.url).origin, CLAUDE_CONFIG_DIR: home });
    else Object.assign(env, { CODEX_HOME: home });
    const asked = harness === "claude" ? [...own, ...words] : [...words, ...own, "exec", "--skip-git-repo-check", "look a word up"];
    const from = docs.sent.length;
    const real = started("/usr/bin/sandbox-exec", ["-p", seal(modelPort, port), program, ...asked], { cwd: work, env });
    const wanted = harness === "claude" ? "tools/call" : "tools/list";
    const calls = () => docs.sent.slice(from);
    await waitUntil(`${harness} asking for ${wanted}`, () => calls().some((each) => each.call === wanted), Boolean, STEP_MS)
      .catch((error) => { console.error(real.text(), JSON.stringify(calls())); throw error; });
    if (harness === "claude") {
      const answered = () => model.sent.find((each) => each.body.includes(ANSWER));
      await waitUntil("the tool's answer back at the model", answered, Boolean, STEP_MS);
      assert.match(answered().body, new RegExp(`${ANSWER} for \\*{${SECRET.length}}`, "u"), "the repeated key is covered");
    }
    await waitUntil(`${harness} to end`, () => ended(real.child), Boolean, STEP_MS).catch(() => real.child.kill());
    const file = join(home, harness === "claude" ? "crazyagent-mcp.json" : "config.toml");
    const token = /Bearer ([^"]+)"/u.exec(readFileSync(file, "utf8"))[1];
    assert.equal(statSync(file).mode & 0o777, 0o600, file);
    assert.ok(![...asked, ...Object.values(env)].some((word) => word.includes(token) || word.includes(SECRET)), "a word or a variable holds the token or the key");
    assert.ok(!real.text().includes(SECRET), "its output holds the key");
    assert.deepEqual(calls().filter((each) => !each.known), [], "every request had the key");
    console.log(`${harness} asked the server: ${calls().map((each) => `${each.method} ${each.call ?? ""}`.trim()).join(", ")}`);
    console.log(`${harness} files with its token: ${holding(token).map((path) => path.slice(folder.length)).join(", ")}`);
  }
  assert.deepEqual(holding(SECRET), [], "a file in a harness's reach holds the key");
  assert.deepEqual(model.sent.filter((each) => JSON.stringify(each).includes(SECRET)), [], "the model was told the key");
  console.log(`the model was asked: ${[...new Set(model.sent.map((each) => each.asked))].join(", ")}`);
  writeFileSync(join(folder, "finish"), "");
  await waitUntil("the relay to end", () => ended(relay.child), Boolean, STEP_MS);
  assert.equal(relay.child.exitCode, 0, relay.text());
  console.log("sealed run passed: the harnesses used a server that wants a key, and the key is nowhere they can read");
} finally {
  writeFileSync(join(folder, "finish"), "");
  for (const child of children) if (child !== relay?.child) child.kill();
  if (relay !== null) await waitUntil("the relay to end", () => ended(relay.child), Boolean, STEP_MS).catch(() => relay.child.kill());
  model.close();
  docs.close();
  rmSync(folder, { recursive: true, force: true });
}
