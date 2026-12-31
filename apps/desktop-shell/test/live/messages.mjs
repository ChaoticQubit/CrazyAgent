import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { settled, until } from "./harness.mjs";
import { installStandIn } from "./editor-stand-in.mjs";
import { isWhole, said, timesTaken } from "./prompts.mjs";
import { waitUntil } from "./wait.mjs";

const ROOT = resolve(import.meta.dirname, "../../../..");
const FIELD = `document.querySelector(".terminal-composer textarea")`;
const MODEL = /messages(\?|$)|responses/u;
/** What each harness shows on its screen only while its input box is there. */
const BOX_SHOWN = { claude: "bypass permissions on", codex: "made-up-model default" };
/** The sizes of the window the last messages are sent at, the smallest it can have first. */
const SIZES = [[760, 560], [1440, 900], [900, 640]];
const LONG = "many words ".repeat(400).trim();
const PARAGRAPH = "more words ".repeat(55).trim();

/** Every kind of message that must reach the model as it was written, from either route. Input:
 * a word found in no other message. */
const kinds = (word) => [
  ["plain", `${word}plain say one`],
  ["long", `${word}long ${LONG} the end`],
  ["lines", `${word}lines one\nline two\nline three\nline four\nline five`],
  ["a paragraph", `${word}paragraph ${PARAGRAPH} the end`],
  ["twelve lines", [`${word}twelve`, ...Array.from({ length: 11 }, (_, at) => `line ${at + 2}`)].join("\n")],
  ["a path first", `/usr/bin ${word}path is a folder`],
  ["a file within", `look at @README.md ${word}within now`],
  ["a file last", `${word}last look at @README.md`],
  ["half a file name last", `${word}half look at @READ`],
  ["a path and a file", `/usr/bin ${word}both and @README.md`],
  ["a dollar word last", `${word}dollar echo $HOME`],
];

/** Writes the files that messages name into a project. Input: its folder. Output: their names. */
export function plantFiles(folder) {
  mkdirSync(join(folder, "docs"));
  for (const name of ["README.md", "docs/README-more.md"]) writeFileSync(join(folder, name), "made up\n");
  return ["README.md", "docs"];
}

/** Turns typing into terminals on beside the message box, and opens the project's editor, a
 * stand-in whose calls go over the host's own bridge. Inputs: the app, `go` to a page, the
 * home and the project's id. Output: `call`, which makes one call and returns its answer. */
export async function openRoutes({ app, go }, home, project) {
  await go("#/settings/terminal");
  await app.tap("Both", `.settings-terminal [aria-label="Typing"]`);
  await settled(app);
  const { ide } = installStandIn(home, ROOT);
  await go(`#/project/${project}/ide`);
  const data = join(ide, "project", project, "server-data");
  await waitUntil("the stand-in editor", () => existsSync(join(data, "pid")), Boolean, 60_000);
  return async (name, args) => {
    writeFileSync(join(data, "call.next"), JSON.stringify({ name, args }));
    renameSync(join(data, "call.next"), join(data, "call"));
    const told = join(data, "told");
    const said = await until(`an answer to ${name}`, () => existsSync(told) && readFileSync(told, "utf8"));
    rmSync(told);
    return JSON.parse(said);
  };
}

/** Sends an agent in sight every kind of message, from the box and from the editor, and holds
 * that each reaches the model whole and once, that one never joins a draft or answers a
 * question, and that the next one goes in after each. Inputs: the app and the words on the
 * terminal in front, the stand-in model, the editor's `call`, the harness and the agent's
 * task. */
export async function sendMessages({ app, front, model, call }, harness, task) {
  const agent = (await call("ide.agents", {})).data.find((each) => each.name === task)?.id;
  assert.ok(agent, `the editor is told of ${task}`);
  const fail = async (error) => { console.error(`${harness}\n${await front()}`); throw error; };
  const shown = (what, find) => until(`${harness}: ${what}`, async () => find(await front())).catch(fail);
  const box = async (text) => {
    await app.page(`${FIELD}.focus(); ${FIELD}.select(); return null`);
    await app.send("key", text);
    assert.equal(await app.page(`return ${FIELD}.value`), text);
    await app.page(`document.querySelector(".terminal-status").textContent = ""; return null`);
    await app.send("key", "\r");
    return until(`${harness}: an end of ${text.slice(0, 30)}`, async () => {
      const [kept, says] = JSON.parse(await app.page(`return JSON.stringify([${FIELD}.value, document.querySelector(".terminal-status").textContent])`));
      return kept === "" ? "sent" : says;
    });
  };
  const editor = async (text) => {
    const { kind, code } = await call("ide.agent_message", { agent, text });
    return kind === "rejected" ? code : "sent";
  };
  const routes = { box, editor };
  const again = /a moment ago|agents_terminal_unread|ide_messages_too_many/u;
  const send = (route, text) => waitUntil(`${harness}, ${route}: an end that is no "try again"`,
    () => routes[route](text), (end) => !again.test(end), 60_000);
  const prompted = (from) => model.sent.slice(from).filter((each) => MODEL.test(each.asked));
  const arrives = async (route, kind, text) => {
    const from = model.sent.length;
    assert.equal(await send(route, text), "sent", `${harness}, ${route}, ${kind}\n${await front()}`);
    const prompts = () => prompted(from).map((each) => said(each).at(-1));
    await waitUntil(`${harness}, ${route}: ${kind} at the model`, () => prompts().some((parts) => isWhole(route, text, parts.at(-1))), Boolean, 30_000)
      .catch((error) => { console.error(JSON.stringify(prompts()).slice(-2000)); return fail(error); });
    console.log(`${harness}, ${route}: ${kind} arrived whole`);
  };
  const refused = async (kind, there, words, code) => {
    await shown(kind, there);
    const from = model.sent.length;
    assert.match(await send("box", "msgrefused"), words, `${harness}: ${kind}`);
    assert.equal(await send("editor", "msgrefused"), code, `${harness}: ${kind}`);
    const after = await front();
    assert.ok(there(after) && !after.includes("msgrefused"), `${harness}: ${kind} is left as it was\n${after}`);
    assert.ok(model.sent.slice(from).every((each) => !each.body.includes("msgrefused")), `${harness}: ${kind}`);
    console.log(`${harness}: ${kind} got no message`);
  };
  const boxBack = () => shown("the input box back", (text) => text.includes(BOX_SHOWN[harness]));

  for (const [kind, text] of kinds("msgbox")) await arrives("box", kind, text);
  for (const [kind, text] of kinds("msgide")) await arrives("editor", kind, text);

  assert.equal(await send("box", "!echo msgshell-$((40 + 2))"), "sent");
  await shown("a command's own output", (text) => text.includes("msgshell-42"));
  await arrives("box", "one after a command", "msgaftershell say two");

  model.after(6_000);
  const begun = model.sent.length;
  await arrives("box", "one that keeps it at work", "msgwork one");
  const atWork = [["box", "msgwork two @README.md"], ["editor", "msgwork three"]];
  for (const [route, text] of atWork) assert.equal(await send(route, text), "sent");
  model.after(0);
  const taken = () => atWork.map(([route, text]) => timesTaken(prompted(begun), route, text));
  await waitUntil(`${harness}: the messages sent at work`, taken, (times) => times.every((each) => each > 0), 60_000)
    .catch((error) => { console.error(JSON.stringify(prompted(begun).map(said)).slice(-2000)); return fail(error); });
  assert.deepEqual(taken(), [1, 1], `${harness}: each message sent at work comes once`);

  await app.send("type", "half a thought");
  await refused("a draft", (text) => text.includes("half a thought"), /already holds text/u, "agents_terminal_draft");
  await app.send("type", "\u0015");
  await shown("no draft", (text) => !text.includes("half a thought"));
  await arrives("box", "one after a draft", "msgafterdraft say three");

  assert.equal(await send("box", "/model"), "sent");
  const away = (text) => !text.includes(BOX_SHOWN[harness]);
  await refused("a question", (text) => /[\u276f\u203a] *\d\./u.test(text) && away(text), /asking you to choose/u, "agents_terminal_asking");
  await app.send("type", "\u001b");
  await boxBack();
  await arrives("editor", "one after a question", "msgafterquestion say four");

  assert.equal(await send("box", "/status"), "sent");
  await refused("a panel", away, /not in sight/u, "agents_terminal_unjudged");
  await app.send("type", "\u001b");
  await boxBack();

  for (const [width, height] of SIZES) {
    await app.size(width, height);
    await settled(app);
    await arrives("box", `a file at ${width}x${height}`, `msgsize${width} look at @README.md`);
    await arrives("editor", `lines at ${width}x${height}`, `msgsize${width}\ntwo\nthree\nfour\nfive`);
    await arrives("box", `a paragraph at ${width}x${height}`, `msgtall${width} ${PARAGRAPH}`);
    await arrives("editor", `a paragraph at ${width}x${height}`, `msgtall${width} ${PARAGRAPH}`);
  }
}
