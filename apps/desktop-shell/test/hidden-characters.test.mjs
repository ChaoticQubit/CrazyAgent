import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { displayText } from "../frontend/view-rich.js";
import { plainText } from "../frontend/sdk/plain.js";

const RUST = readFileSync(new URL("../../../crates/sdk/rust/src/hidden.rs", import.meta.url), "utf8");
const LITERAL = String.raw`'\\u\{([0-9a-f]+)\}'`;
const RANGE = new RegExp(`${LITERAL}(?:\\.\\.=${LITERAL})?`, "gu");
const HIDDEN_SHAPE = /^\(c\.is_control\(\)&&c!='\\n'&&c!='\\t'\)(?:\|\|c==R)*\|\|matches!\(c,R(?:\|R)*,?\)$/u;
const BASE_SHAPE = /^matches!\(c,R(?:\|R)*,?\)$/u;

/** The code points one Rust function names. Inputs: its name and the shape its body has with
 * every character written as R. Output: a set of them. Fails when the body has another shape. */
function named(name, shape) {
  const body = new RegExp(`fn ${name}\\(c: char\\) -> bool \\{\\n(.*?)\\n\\}\\n`, "su").exec(RUST)?.[1];
  assert.ok(body !== undefined, `${name} is in hidden.rs`);
  assert.match(body.replace(RANGE, "R").replace(/\s+/gu, ""), shape, `${name} reads as one list`);
  const points = new Set();
  for (const [, first, last = first] of body.matchAll(RANGE)) {
    for (let point = parseInt(first, 16); point <= parseInt(last, 16); point += 1) points.add(point);
  }
  return points;
}

function* characters() {
  for (let point = 0; point <= 0x10ffff; point += 1) {
    if (point < 0xd800 || point > 0xdfff) yield [point, String.fromCodePoint(point)];
  }
}

const isControl = (point) => point <= 0x1f || (point >= 0x7f && point <= 0x9f);
const code = (point) => `U+${point.toString(16)}`;

test("a page writes out exactly the characters the sdk calls hidden", () => {
  const hidden = named("hidden_char", HIDDEN_SHAPE);
  assert.ok(hidden.size > 4_096, `${hidden.size}`);
  const wrong = { displayText: [], plainText: [] };
  for (const [point, text] of characters()) {
    if (point === 0x09 || point === 0x0a) continue;
    const expected = hidden.has(point) || isControl(point);
    if ((displayText(text) !== text) !== expected) wrong.displayText.push(code(point));
    if ((plainText(text) !== text) !== expected) wrong.plainText.push(code(point));
  }
  assert.deepEqual(wrong, { displayText: [], plainText: [] });
  for (const kept of ["\t", "\n"]) assert.equal(displayText(kept), kept);
});

test("a selector stays after exactly the characters the sdk starts an emoji from", () => {
  const bases = named("emoji_base", BASE_SHAPE);
  assert.ok(bases.size > 1_000, `${bases.size}`);
  const wrong = { displayText: [], plainText: [] };
  for (const [point, text] of characters()) {
    const given = `${text}\ufe0f`;
    if (displayText(given).endsWith("\ufe0f") !== bases.has(point)) wrong.displayText.push(code(point));
    if (plainText(given).endsWith("\ufe0f") !== bases.has(point)) wrong.plainText.push(code(point));
  }
  assert.deepEqual(wrong, { displayText: [], plainText: [] });
});
