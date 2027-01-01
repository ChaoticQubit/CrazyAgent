import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { readdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { waitUntil } from "./wait.mjs";

/** The stand-in for every model provider of a live run, and the checks that fail the run when
 * anything in it could reach, or tried to reach, past this computer. */

/** What the stand-in says in every refusal, so a screen shows it was answered here. */
export const REFUSAL = "made-up-endpoint";
export const MODEL = "made-up-model";
export const KEY = "made-up-key";
const ASKED = /^(GET \/v1\/models|POST \/v1\/(messages|messages\/count_tokens|responses))(\?[^ ]*)?$/u;
const DENIED = /Sandbox: (.+?)\((\d+)\) deny\(\d+\) network-outbound (.*)$/u;
const TOLD_AT = /^(\d{4}-\d\d-\d\d) (\d\d:\d\d:\d\d\.\d+) /u;
const SAMPLE_MS = 100;
/** How long before it was first seen and after it was last seen a process may have been refused:
 * the system tells a refusal late, and gives the number to another process much later. */
const BEFORE_MS = 2_000;
const AFTER_MS = 10_000;
/** The socket a name lookup goes through. */
const LOOKUP = "/private/var/run/mDNSResponder";
/** The ports the host's key relays listen on, on macOS. */
const RELAY_PORTS = [41_428, 41_555];

/** One Messages reply as a stream of events: a call of the named tool, or with none a word. */
function streamed(tool) {
  const events = [
    ["message_start", { message: { id: "msg_1", type: "message", role: "assistant", model: MODEL, content: [], stop_reason: null, stop_sequence: null, usage: { input_tokens: 1, output_tokens: 1 } } }],
    ["content_block_start", { index: 0, content_block: tool === null ? { type: "text", text: "" } : { type: "tool_use", id: "toolu_1", name: tool, input: {} } }],
    ["content_block_delta", { index: 0, delta: tool === null ? { type: "text_delta", text: "finished" } : { type: "input_json_delta", partial_json: "{}" } }],
    ["content_block_stop", { index: 0 }],
    ["message_delta", { delta: { stop_reason: tool === null ? "end_turn" : "tool_use", stop_sequence: null }, usage: { output_tokens: 1 } }],
    ["message_stop", {}],
  ];
  return events.map(([type, more]) => `event: ${type}\ndata: ${JSON.stringify({ type, ...more })}\n\n`).join("");
}

/** Answers on the loopback as a model provider that lists one model and refuses every prompt.
 * Input: a tool to call once instead when a prompt offers it, or null. Output: its base URL,
 * the requests it was sent, `after`, which sets how many milliseconds a prompt waits for its
 * refusal, and the close. */
export async function standIn(tool = null) {
  const sent = [];
  let wait = 0;
  const server = createServer((request, response) => {
    let body = "";
    request.on("data", (part) => { body += part; });
    request.on("end", () => {
      sent.push({ asked: `${request.method} ${request.url}`, headers: request.headers, body });
      const listing = request.method === "GET";
      if (tool !== null && /^\/v1\/messages(\?|$)/u.test(request.url)) {
        const calling = body.includes(`"name":"${tool}"`) && !body.includes('"type":"tool_result"');
        response.writeHead(200, { "content-type": "text/event-stream" });
        response.end(streamed(calling ? tool : null));
        return;
      }
      setTimeout(() => {
        response.writeHead(listing ? 200 : 400, { "content-type": "application/json" });
        response.end(JSON.stringify(listing ? { data: [{ id: MODEL }] }
          : { type: "error", error: { type: "invalid_request_error", message: REFUSAL } }));
      }, listing ? 0 : wait);
    });
  });
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
  const close = () => {
    server.close();
    server.closeAllConnections();
  };
  return { url: `http://127.0.0.1:${server.address().port}/v1`, sent, after: (ms) => { wait = ms; }, close };
}

/** Fails on a request a harness has no reason to make of its model. Input: the requests. */
export function assertExpected(sent) {
  assert.deepEqual(sent.map((each) => each.asked).filter((asked) => !ASKED.test(asked)), []);
}

const query = (state, sql) => execFileSync("/usr/bin/sqlite3", ["-cmd", ".timeout 5000", join(state, "engine.db"), sql], { encoding: "utf8" });

/** Fails when the host holds an account it would take off this computer: a sign-in, whose use
 * it asks the provider for by itself, or an address other than the loopback. Input: the host's
 * state folder. */
export function assertNoAccountOutside(state) {
  const outside = query(state, "SELECT name FROM model_accounts WHERE method='subscription' OR url IS NULL OR url NOT LIKE 'http://127.0.0.1:%'");
  assert.equal(outside, "", "an account reaches past this computer");
}

/** What a run does on a page with the mouse and the keyboard. Inputs: the app and its waits.
 * Output: a press on what an expression finds, and typing over a field's text. */
export function hands({ app, settled, until }) {
  const click = async (found) => {
    await settled(app);
    const at = await until("the control", () => app.page(`
      const found = ${found};
      if (!found) return null;
      found.scrollIntoView({ block: "center" });
      const box = found.getBoundingClientRect();
      return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2);`));
    await app.send("mouse", at);
  };
  const type = async (selector, text) => {
    await settled(app);
    await app.page(`const field = document.querySelector(${JSON.stringify(selector)}); field.focus(); field.select(); return null`);
    await app.send("key", text);
  };
  return { click, type };
}

/** Adds the account Claude Code runs on: a URL account with a key, saved on the screens so the
 * host binds the key to the stand-in's address, then named an Anthropic one, which the screens
 * offer at the provider's own address alone. Inputs: the app, its navigation and press, the
 * host's state folder and the stand-in's URL. */
export async function addClaudeAccount({ app, go, press, settled, until }, state, url) {
  const { click, type } = hands({ app, settled, until });
  await go("#/settings/accounts");
  await press("Add account", ".frame-main", "OpenAI-compatible URL");
  await click(`[...document.querySelectorAll(".frame-main button")].find((each) => each.innerText.startsWith("OpenAI-compatible URL"))`);
  await until("the form", () => app.page(`return document.querySelector("[id$='-field-account-url']") !== null`));
  await type("[id$='-field-account-name']", "Claude 1");
  await type("[id$='-field-account-url']", url);
  await type("[id$='-field-account-model']", MODEL);
  await click(`document.querySelector("[id$='-account-keyed']")`);
  await settled(app);
  await app.tap("Add account", ".frame-main form");
  await until("the key sheet", () => app.page(`return document.getElementById("ask-key") !== null`));
  await type("#ask-key", KEY);
  await press("Save key", ".ask-panel", "Saved.");
  nameAccount(state);
}

/** Names the added account an Anthropic one. Input: the host's state folder. */
export const nameAccount = (state) =>
  query(state, "UPDATE model_accounts SET provider='anthropic_api', method='api_key', model='native-default' WHERE name='Claude 1'");

/** Adds a second account to the one pool, for Codex, which needs no key. Inputs: the host's
 * state folder and the stand-in's URL. */
export function addCodexAccount(state, url) {
  query(state, `INSERT INTO model_accounts(provider,method,name,url,model,keyed,signed_in) VALUES('local','url','Local 1','${url}','${MODEL}',0,1);`
    + "INSERT INTO model_pool_members(pool,position,account) SELECT id,9,last_insert_rowid() FROM model_pools");
}

/** Sets the project's network to None on its Agent access screen, and fails unless a fresh read of
 * that screen shows it was saved. Without this an agent's sandbox has a proxy to every public
 * address. Inputs: the app, its navigation, the yes to a sheet and the project id. */
export async function closeNetwork({ agree, app, go, settled, until }, project) {
  await until("the project's network saved as None", async () => {
    await go(`#/project/${project}/overview`);
    await go(`#/project/${project}/settings-access`);
    const chosen = await until("the network choice", () => app.page(`
      const card = [...document.querySelectorAll(".frame-main button.ui-card")].find((each) => each.innerText.trim().split("\\n")[0] === "None");
      return card === undefined ? null : card.innerText.includes("Selected") ? "None" : "another"`));
    if (chosen === "None" && !(await app.text()).includes("Not saved yet.")) return true;
    await app.card("None");
    await settled(app);
    await app.tap("Save agent access", ".frame-main");
    await agree(app);
    await settled(app);
    return false;
  });
}

/** Fails when an installed sandbox profile lets its run connect to anything but the stand-in,
 * a key relay or a socket of this computer. A proxy's port fails it too, since a proxy leads
 * anywhere. Inputs: the host's state folder and the stand-in's URL. */
export function assertSealed(state, url) {
  const folder = join(state, "sandbox-profiles");
  const profiles = readdirSync(folder).filter((name) => name.endsWith(".sb"));
  assert.ok(profiles.length > 0, "a run holds a sandbox profile");
  for (const name of profiles) assert.deepEqual(open(readFileSync(join(folder, name), "utf8"), Number(new URL(url).port)), [], name);
}

/** The network rules of a profile that could leave this computer. Inputs: its text and the
 * stand-in's port. Output: every outbound rule that names neither that port, a relay's, nor a
 * socket other than the name lookup one. */
export function open(profile, port) {
  return profile.split("\n").filter((line) => /^\(allow network(-outbound|\*)/u.test(line)).filter((line) => {
    if (/^\(allow network-outbound \(remote unix-socket .*\)\)$/u.test(line)) return false;
    const found = Number(/^\(allow network-outbound \(remote ip "localhost:(\d+)"\)\)$/u.exec(line)?.[1]);
    return found !== port && !(found >= RELAY_PORTS[0] && found <= RELAY_PORTS[1]);
  });
}

/** Notes the processes that run now, each with the spans it was seen in. Inputs: the spans by
 * process id, the ids and the time. Output: the spans, changed in place. */
export function sighted(seen, pids, now) {
  for (const pid of pids) {
    const spans = seen.get(pid) ?? [];
    const last = spans.at(-1);
    if (last !== undefined && now - last.to <= AFTER_MS) last.to = now;
    else spans.push({ from: now, to: now });
    seen.set(pid, spans);
  }
  return seen;
}

/** The refused connections of a run's own processes. A line that tells no time counts whenever
 * its process was seen. Inputs: the system log's lines and the spans each process id was seen
 * in. Output: program and target of each. */
export function refused(lines, seen) {
  return lines.flatMap((line) => {
    const found = DENIED.exec(line);
    const spans = seen.get(Number(found?.[2])) ?? [];
    const told = TOLD_AT.exec(line);
    const at = told === null ? null : new Date(`${told[1]}T${told[2]}`).getTime();
    const ours = spans.some(({ from, to }) => at === null || (at >= from - BEFORE_MS && at <= to + AFTER_MS));
    return ours ? [`${found[1]} ${found[3]}`] : [];
  });
}

/** Parts the refused connections into name lookups and the rest. The real harnesses look
 * names up on every start, which the sandbox refuses before anything leaves. Input: the
 * refusals. Output: the programs that looked a name up and the refusals of anything else. */
export function parted(refusals) {
  const lookups = refusals.filter((each) => each.endsWith(` ${LOOKUP}`));
  const programs = [...new Set(lookups.map((each) => each.slice(0, -LOOKUP.length - 1)))];
  return { lookups: programs, others: refusals.filter((each) => !lookups.includes(each)) };
}

/** Watches the system log for connections a sandbox refused to this run's processes. Input:
 * what names them now. Output: the check, which fails on any but a name lookup, and the close. */
export async function watch(pids) {
  const log = spawn("/usr/bin/log", ["stream", "--style", "compact", "--predicate", 'eventMessage CONTAINS "network-outbound"']);
  let text = "";
  log.stdout.on("data", (part) => { text += part; });
  const heard = (when) => {
    const mark = `network-outbound watch ${process.pid} ${when} ${Date.now()}`;
    return waitUntil(`the log watch hearing its own mark, ${when}`, () => {
      execFileSync("/usr/bin/logger", [mark]);
      return text.includes(mark);
    }, Boolean, 30_000);
  };
  await heard("starting").catch((error) => { log.kill(); throw error; });
  const seen = new Map();
  const timer = setInterval(() => sighted(seen, pids(), Date.now()), SAMPLE_MS);
  return {
    async assertNone() {
      await heard("ending");
      assert.equal(log.exitCode, null, "the log watch ended early");
      const { lookups, others } = parted(refused(text.split("\n"), seen));
      console.log(`name lookups the sandbox refused: ${lookups.join(", ") || "none"}`);
      assert.deepEqual(others, [], "a harness tried to connect past this computer");
    },
    close() {
      clearInterval(timer);
      log.kill();
    },
  };
}
