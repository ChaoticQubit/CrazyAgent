import assert from "node:assert/strict";
import { createRequire } from "node:module";
import test from "node:test";

const { Typed } = createRequire(import.meta.url)("../out/screen.js");

const [OPEN, CLOSE] = ["\x1b[200~", "\x1b[201~"];

/** What a terminal sends for its parts. Each part is a text, or a number of milliseconds that pass. */
function sent(...parts) {
  let now = 5;
  const typed = new Typed(() => now);
  return parts.flatMap((part) => (typeof part === "number" ? ((now += part), []) : [typed.sent(part)]));
}

/** The text of an input that is typed and not pasted, by the marks a shell reads. */
function run(input) {
  return input
    .split(OPEN)
    .map((text, at) => (at === 0 ? text : text.split(CLOSE).slice(1).join("")))
    .join("");
}

test("a whole paste ends where the editor ended it, and only the editor's Enter runs it", () => {
  assert.deepEqual(sent(`${OPEN}ls${CLOSE}\r`, "a", "\r", "\x03", "\x1b", "\x1b[A", "\x1bf", "ls\r"), [
    `${OPEN}ls${CLOSE}\r`,
    ..."a|\r|\x03|\x1b|\x1b[A|\x1bf|ls\r".split("|"),
  ]);
  assert.deepEqual(sent(`${OPEN}ls${CLOSE}`, "\r", "\x03"), [`${OPEN}ls${CLOSE}`, "\r", "\x03"]);
  assert.deepEqual(sent(`${OPEN}a\tb\r\n\x03\x9b\x7f\u20ac${CLOSE}`), [`${OPEN}a\tb\r\n\u20ac${CLOSE}`]);
  assert.deepEqual(sent(`${OPEN}${CLOSE}\r`), [`${OPEN}${CLOSE}\r`]);
});

test("a mark inside the pasted text is taken out, however it is written", () => {
  const marks = [CLOSE, OPEN, "\x1b[0201~", "\x1b[000201~", "\x1b[201;~", "\x1b[201;5~", "\x1b[0201:1;2~", "\x9b201~"];
  for (const mark of marks) {
    for (const enter of ["", "\r"]) {
      assert.deepEqual(sent(`${OPEN}x${mark}\rrm\r${CLOSE}${enter}`), [`${OPEN}x\rrm\r${CLOSE}${enter}`], JSON.stringify(mark));
    }
    if (mark === CLOSE) continue;
    const cut = sent(`${OPEN}x`, mark, `rm\r${CLOSE}`, "\r");
    assert.equal(cut.join(""), `${OPEN}xrm\r${CLOSE}\r`, JSON.stringify(mark));
  }
});

test("a paste cut anywhere outside a mark in its text stays one paste", () => {
  const whole = `${OPEN}one\rtwo\x1b[0201~\rthree${CLOSE}\r`;
  for (let cut = OPEN.length; cut < whole.length; cut += 1) {
    for (let next = cut; next < whole.length; next += 1) {
      const parts = sent(whole.slice(0, cut), whole.slice(cut, next), whole.slice(next), "\r");
      assert.equal(parts.join(""), `${OPEN}one\rtwo\rthree${CLOSE}\r\r`, `${cut} ${next}`);
    }
  }
});

test("a paste cut in two runs nothing of its text beyond an Enter right after a mark", () => {
  const whole = `${OPEN}a${CLOSE}\rrm\r${CLOSE}`;
  for (let cut = 1; cut < whole.length; cut += 1) {
    const typed = run(sent(whole.slice(0, cut), whole.slice(cut)).join(""));
    const afterEnter = cut === `${OPEN}a${CLOSE}\r`.length;
    const inFirstMark = cut < OPEN.length;
    assert.equal(typed, inFirstMark ? whole.slice(0, cut) : afterEnter ? "\r" : "", `${cut}`);
  }
});

test("a paste left open takes control keys as they are and is over after a pause", () => {
  const keys = ["\x03", "\x1b[B", "\x1bOC", "\x1b[1;5D", "\x1b[3~", "\x7f"];
  assert.deepEqual(sent(`${OPEN}x`, ...keys, `y${CLOSE}`), [`${OPEN}x`, ...keys, `y${CLOSE}`]);
  assert.deepEqual(sent(`${OPEN}x\x1b[2`, 1_000, "ls\r", "\r"), [`${OPEN}x`, `${CLOSE}ls\r`, "\r"]);
  assert.deepEqual(sent(`${OPEN}x`, 600, "a", 600, "\r"), [`${OPEN}x`, "a", `${CLOSE}\r`]);
  assert.deepEqual(sent(`${OPEN}x`, 1_000, `rm\r${CLOSE}`), [`${OPEN}x`, `${CLOSE}${OPEN}rm\r${CLOSE}`]);
  assert.deepEqual(sent(`${OPEN}x`, 1_000, `${OPEN}y${CLOSE}\r`), [`${OPEN}x`, `${CLOSE}${OPEN}y${CLOSE}\r`]);
});

test("an end mark cut in many parts is held only so far", () => {
  const zeros = Array.from({ length: 200 }, () => "0".repeat(1_000));
  const parts = sent(`${OPEN}x\x1b[`, ...zeros, "201~\r", `y${CLOSE}`);
  assert.equal(run(parts.join("")), "");
  assert.ok(parts[1].length > 900, "a long run of digits is not kept back");
});
