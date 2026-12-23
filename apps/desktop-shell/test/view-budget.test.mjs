import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { view } = await import(new URL("view.js", FRONTEND).href);
const rich = await import(new URL("view-rich.js", FRONTEND).href);

const TEXT_NOTICE = "This text is too large to show.";
const PAGE_NOTICE = "Part of this page is too large to show.";
const MIB = 1_048_576;

function stack(count) {
  return { component: { kind: "stack", direction: "column", gap: 2 }, children: Array.from({ length: count }, (_, at) => at + 1) };
}

function markdownNode(text) {
  return { component: { kind: "markdown", text } };
}

function pageOf(texts) {
  return { root: 0, nodes: [stack(texts.length), ...texts.map(markdownNode)] };
}

function sharedPage(count, text) {
  return { root: 0, nodes: [stack(count), ...Array(count).fill(markdownNode(text))] };
}

function count(node) {
  let total = 0;
  const pending = [node];
  while (pending.length > 0) {
    const next = pending.pop();
    total += 1;
    for (const kid of next.kids) pending.push(kid);
  }
  return total;
}

function noticesIn(node) {
  const found = { text: 0, page: 0 };
  const pending = [node];
  while (pending.length > 0) {
    const next = pending.pop();
    const mark = next.attrs["data-notice"];
    if (mark === "text") {
      assert.equal(next.text, TEXT_NOTICE);
      found.text += 1;
    }
    if (mark === "page") {
      assert.equal(next.text, PAGE_NOTICE);
      found.page += 1;
    }
    for (const kid of next.kids) pending.push(kid);
  }
  return found;
}

const DENSE = "*a".repeat(MIB / 2);
const TABLE_ROW = `|${"a|".repeat(32)}\n`;
const TABLE = `${TABLE_ROW}|${"-|".repeat(32)}\n${TABLE_ROW.repeat(Math.floor((8192 - 140) / TABLE_ROW.length))}`;

test("the budgets are module constants", () => {
  assert.equal(typeof rich.MARKDOWN_TEXT_BUDGET, "number");
  assert.equal(typeof rich.PAGE_NODE_BUDGET, "number");
});

test("64 shared 1 MiB texts draw within the node budget and say so", () => {
  const tree = view(sharedPage(64, DENSE));
  assert.ok(count(tree) <= rich.PAGE_NODE_BUDGET);
  const notices = noticesIn(tree);
  assert.equal(notices.page, 1);
  assert.ok(notices.text + notices.page >= 1);
});

test("2,047 shared 1 MiB texts draw within the node budget and say so", () => {
  const tree = view(sharedPage(2047, DENSE));
  assert.ok(count(tree) <= rich.PAGE_NODE_BUDGET);
  const notices = noticesIn(tree);
  assert.equal(notices.page, 1);
});

test("2,047 distinct 8 KiB tables draw within the node budget and say so", () => {
  const distinct = Array.from({ length: 2047 }, (_, at) => `${TABLE}\n${at}`);
  const tree = view(pageOf(distinct));
  assert.ok(count(tree) <= rich.PAGE_NODE_BUDGET);
  assert.equal(noticesIn(tree).page, 1);
});

test("a single 1 MiB markdown node stays within the node budget", () => {
  const tree = view(pageOf([DENSE]));
  assert.ok(count(tree) <= rich.PAGE_NODE_BUDGET);
});

test("a text over the remaining text budget is not drawn and shows the shell notice", () => {
  const plain = "word ".repeat(Math.floor(MIB / 5));
  const copies = Math.floor(rich.MARKDOWN_TEXT_BUDGET / plain.length) + 2;
  const tree = view(pageOf(Array.from({ length: copies }, (_, at) => `${at} ${plain}`.slice(0, plain.length))));
  assert.ok(count(tree) <= rich.PAGE_NODE_BUDGET);
  assert.ok(noticesIn(tree).text >= 1);
});

test("a page under both budgets draws in full with no notice", () => {
  const tree = view(pageOf(["# one\n\nsome *text*", "two", "| a |\n|---|\n| b |"]));
  const notices = noticesIn(tree);
  assert.deepEqual(notices, { text: 0, page: 0 });
  assert.equal(tree.kids.length, 3);
});

test("a page just under the text budget draws every text", () => {
  const each = Math.floor(rich.MARKDOWN_TEXT_BUDGET / 4);
  const body = "x".repeat(each - 1);
  const tree = view(pageOf([body, body, body, body]));
  assert.deepEqual(noticesIn(tree), { text: 0, page: 0 });
  assert.equal(tree.kids.length, 4);
});

test("the budgets reset between two draws", () => {
  const big = "x".repeat(Math.floor(rich.MARKDOWN_TEXT_BUDGET * 0.75));
  const page = pageOf([big, big.slice(1)]);
  const first = view(page);
  const second = view(page);
  assert.deepEqual(noticesIn(first), noticesIn(second));
  assert.equal(noticesIn(first).text, 1);
  assert.equal(count(first), count(second));
});

test("the page budget resets between two draws", () => {
  const page = sharedPage(64, DENSE);
  const first = view(page);
  const second = view(page);
  assert.equal(count(first), count(second));
  assert.equal(noticesIn(second).page, 1);
});

test("the notice text is the shell's own, never plugin data", () => {
  const hostile = pageOf([PAGE_NOTICE, TEXT_NOTICE, "x".repeat(rich.MARKDOWN_TEXT_BUDGET + 1)]);
  const tree = view(hostile);
  assert.deepEqual(noticesIn(tree), { text: 1, page: 0 });
});
