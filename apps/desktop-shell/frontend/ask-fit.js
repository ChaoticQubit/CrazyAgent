const CLUSTERS = new Intl.Segmenter(undefined, { granularity: "grapheme" });
const PLAIN = /^[\n\x20-\x7e]*$/u;

/** Text with every character written as its code but plain ASCII, which breaks anywhere. */
export function codes(text) {
  return text.replace(/[^\n\x20-\x7e]/gu, (mark) => `\\u{${mark.codePointAt(0).toString(16)}}`);
}

/** Text with each character that sticks out, with the marks on it, written as codes. Inputs: the
 * text and sticks, which says whether the part between two places of it is drawn past the edge.
 * Output: the text, the same one when nothing sticks out or only plain ASCII does. */
export function spelled(text, sticks) {
  if (PLAIN.test(text) || !sticks(0, text.length)) return text;
  const starts = [...CLUSTERS.segment(text)].map(({ index }) => index);
  starts.push(text.length);
  /** The part between two of the starts, what sticks out of it written as codes. */
  const part = (from, to) => {
    const piece = text.slice(starts[from], starts[to]);
    if (PLAIN.test(piece) || !sticks(starts[from], starts[to])) return piece;
    if (to - from === 1) return codes(piece);
    const middle = (from + to) >> 1;
    return part(from, middle) + part(middle, to);
  };
  return part(0, starts.length - 1);
}

/** How far a letter may be drawn above and below the foot of its line, so it stays off the
 * letters of the lines around it: their tails and their height, as parts of the text's size. */
const TAIL = 0.25;
const HEIGHT = 0.76;
/** A letter of a shaped script; a browser may leave marks unstacked on a canvas without one. */
const SHAPED = " \u0e01";

/** Which parts of an element's text are drawn over the lines around theirs, or over more than the
 * next letter. Input: the element. Output: whether a part, a letter or a word, is. */
function covering(element) {
  const doc = element.ownerDocument;
  const style = doc.defaultView.getComputedStyle(element);
  const size = Number.parseFloat(style.fontSize);
  const line = Number.parseFloat(style.lineHeight) || size * 1.3;
  const pen = doc.createElement("canvas").getContext("2d");
  pen.font = `${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const known = new Map();
  return (part) => {
    if (!known.has(part)) {
      known.set(part, [part, part + SHAPED].map((text) => pen.measureText(text)).some((ink) =>
        ink.actualBoundingBoxAscent > line - TAIL * size || ink.actualBoundingBoxDescent > line - HEIGHT * size
        || ink.actualBoundingBoxLeft > size || ink.actualBoundingBoxRight - ink.width > size));
    }
    return known.get(part);
  };
}

/** Keeps every line of a sheet's text inside the sheet sideways and off the lines around it. What
 * sticks out is written as codes, first the characters that do, then the whole text, and stays
 * so. Inputs: the panel and those of its children whose text the owner must be able to read.
 * Output: fit, which measures the text as it is laid out now and answers whether it wrote any
 * anew and whether all of it is inside. */
export function createFit(panel, kids) {
  /** The text each node had when its letters were last measured. */
  const measured = new WeakMap();

  function* leaves(node) {
    if (node.nodeType === 3) yield node;
    else for (const kid of node.childNodes) yield* leaves(kid);
  }

  /** The text of a node with each letter that covers another line written as codes, and each word
   * that does so only as a whole, since joined letters may be drawn higher than one alone. */
  function uncovered(node) {
    if (PLAIN.test(node.data) || measured.get(node) === node.data) return node.data;
    const covers = covering(node.parentNode);
    const clear = (part) => PLAIN.test(part) || !covers(part) ? part : codes(part);
    const text = node.data.replace(/ ?[^ \n]+/gu, (word) => PLAIN.test(word)
      ? word : clear([...CLUSTERS.segment(word)].map(({ segment }) => clear(segment)).join("")));
    measured.set(node, text);
    return text;
  }

  /** The sides no line of a text may pass: those of every box around it. */
  function sides(node) {
    let [left, right] = [-Infinity, Infinity];
    for (let box = node.parentNode; box !== null; box = box === panel ? null : box.parentNode) {
      const from = box.getBoundingClientRect().left + box.clientLeft;
      left = Math.max(left, from);
      right = Math.min(right, from + box.clientWidth);
    }
    return [left - 1, right + 1];
  }

  function sticking(node) {
    const [least, most] = sides(node);
    const range = node.ownerDocument.createRange();
    return (from, to) => {
      range.setStart(node, from);
      range.setEnd(node, to);
      return [...range.getClientRects()].some(({ left, right, width }) => width > 0 && (left < least || right > most));
    };
  }

  return () => {
    let changed = false;
    let inside = true;
    for (const node of kids.flatMap((kid) => [...leaves(kid)])) {
      const write = (text) => {
        if (text === node.data) return;
        node.data = text;
        changed = true;
      };
      write(uncovered(node));
      if (sticking(node)(0, node.data.length)) write(spelled(node.data, sticking(node)));
      if (sticking(node)(0, node.data.length)) write(codes(node.data));
      inside &&= !sticking(node)(0, node.data.length);
    }
    return { changed, inside };
  };
}
