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
  const box = { nodeType: 1, parentNode: null, clientLeft: 0, clientWidth: width, reads: 0 };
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
