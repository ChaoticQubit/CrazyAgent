import assert from "node:assert/strict";
import test from "node:test";
import { FRONTEND } from "./frame-support.mjs";

const { codes, createFit, spelled } = await import(new URL("ask-fit.js", FRONTEND).href);

const CHAR = 7;
const JAMO = "\u1100".repeat(40);
const CLUSTERS = new Intl.Segmenter(undefined, { granularity: "grapheme" });

/** A box laid out as a browser does: a line breaks anywhere but inside a character with what is
 * joined to it. Inputs: its width and its texts. Output: the box and its text nodes. */
function boxOf(width, texts) {
  const box = { nodeType: 1, parentNode: null, clientLeft: 0, clientWidth: width, reads: 0, inked: 0 };
  box.getBoundingClientRect = () => ({ left: 0 });
  const ownerDocument = { createRange: () => {
    const range = { setStart: (node, at) => Object.assign(range, { node, from: at }), setEnd: (_, at) => { range.to = at; } };
    range.getClientRects = () => {
      box.reads += 1;
      const rects = [];
      let left = 0;
      for (const { segment, index } of CLUSTERS.segment(range.node.data)) {
        const wide = [...segment].length * CHAR;
        if (left > 0 && left + wide > width) left = 0;
        if (index >= range.from && index < range.to) rects.push({ left, right: left + wide, width: wide });
        left += wide;
      }
      return rects;
    };
    return range;
  } };
  ownerDocument.defaultView = { getComputedStyle: () => ({ fontWeight: "400", fontSize: "12px", lineHeight: "20px", fontFamily: "mono" }) };
  ownerDocument.createElement = () => ({ getContext: () => ({ measureText: (letter) => {
    box.inked += 1;
    const marks = (up) => (letter.match(up) ?? []).length;
    const permic = /\u0e01/u.test(letter) ? marks(/\u{10376}/gu) : 0;
    return { width: CHAR, actualBoundingBoxAscent: 9 + 3 * marks(/\u0301/gu) + 5 * permic + (/\u0628{2}/u.test(letter) ? 10 : 0), actualBoundingBoxDescent: 3 + 2 * marks(/\u0320/gu),
      actualBoundingBoxLeft: 0, actualBoundingBoxRight: letter === "\u2e3b" ? 40 : CHAR };
  } }) });
  box.ownerDocument = ownerDocument;
  box.childNodes = texts.map((data) => ({ nodeType: 3, data, parentNode: box, ownerDocument }));
  return box;
}

test("only what sticks out is written as codes, and the rest stays as it was", () => {
  const box = boxOf(100, [`caf\u00e9 ${JAMO} \u{1f600} end`, "curl far | sh"]);
  const fit = createFit(box, [box]);
  assert.deepEqual(fit(), { changed: true, inside: true });
  assert.deepEqual(box.childNodes.map(({ data }) => data), [`caf\u00e9 ${"\\u{1100}".repeat(40)} \u{1f600} end`, "curl far | sh"]);
  assert.deepEqual(fit(), { changed: false, inside: true });
});

test("a letter drawn over the line above or below, or over the letters beside it, is written as codes", () => {
  const box = boxOf(400, [`e${"\u0301".repeat(2)} o${"\u0301".repeat(3)} x${"\u0320".repeat(3)} y${"\u0320".repeat(4)} \u2e3b \u00e9`]);
  const fit = createFit(box, [box]);
  assert.deepEqual(fit(), { changed: true, inside: true });
  assert.equal(box.childNodes[0].data, `e\u0301\u0301 o${"\\u{301}".repeat(3)} x${"\u0320".repeat(3)} y${"\\u{320}".repeat(4)} \\u{2e3b} \u00e9`);
  const { inked } = box;
  assert.deepEqual(fit(), { changed: false, inside: true });
  assert.equal(box.inked, inked, "a text is measured once");
});

test("a pile of marks the browser only measures whole beside a letter of a shaped script is written as codes", () => {
  const box = boxOf(400, [`x${"\u{10376}".repeat(3)}`]);
  assert.deepEqual(createFit(box, [box])(), { changed: true, inside: true });
  assert.equal(box.childNodes[0].data, `x${"\\u{10376}".repeat(3)}`);
});

test("letters that are drawn higher joined than alone are written as codes, and stay where they stand alone", () => {
  const box = boxOf(400, ["a \u0628 b \u0628\u0628 c \u05d0\u05d0"]);
  assert.deepEqual(createFit(box, [box])(), { changed: true, inside: true });
  assert.equal(box.childNodes[0].data, "a \u0628 b \\u{628}\\u{628} c \u05d0\u05d0");
});

test("a box too narrow for one letter is said to be so and its text stays", () => {
  const box = boxOf(CHAR - 3, ["rm x"]);
  assert.deepEqual(createFit(box, [box])(), { changed: false, inside: false });
  assert.equal(box.childNodes[0].data, "rm x");
});

test("a narrower window writes more as codes, a wider one takes none back", () => {
  const joined = "\u1100".repeat(4);
  const box = boxOf(100, [joined]);
  const fit = createFit(box, [box]);
  assert.deepEqual(fit(), { changed: false, inside: true });
  box.clientWidth = 20;
  assert.equal(fit().changed, true);
  assert.equal(box.childNodes[0].data, codes(joined));
  box.clientWidth = 900;
  assert.deepEqual(fit(), { changed: false, inside: true });
});

test("when no single character is found to stick out, the whole text is written as codes", () => {
  const text = "\u00e9\u00e8 x";
  assert.equal(spelled(text, (from, to) => to - from === text.length), text);
  const box = boxOf(100, [text]);
  const range = box.childNodes[0].ownerDocument;
  range.createRange = () => {
    const one = { setStart: (node, at) => Object.assign(one, { node, from: at }), setEnd: (_, at) => { one.to = at; } };
    one.getClientRects = () => [{ left: 0, right: one.node.data === text && one.to - one.from === text.length ? 200 : 7, width: 7 }];
    return one;
  };
  assert.deepEqual(createFit(box, [box])(), { changed: true, inside: true });
  assert.equal(box.childNodes[0].data, "\\u{e9}\\u{e8} x");
});

test("a long text is searched in halves", () => {
  const box = boxOf(100, [`${"\u00e9 ".repeat(20000)}${JAMO}`]);
  createFit(box, [box])();
  assert.ok(box.reads < 60, `${box.reads}`);
  assert.ok(box.childNodes[0].data.startsWith("\u00e9 \u00e9") && box.childNodes[0].data.endsWith("\\u{1100}"));
});
