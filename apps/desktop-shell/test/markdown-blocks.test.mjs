import assert from "node:assert/strict";
import test from "node:test";
import { headings, markdownLinks, parseMarkdown, TABLE_CELLS_MAX } from "../frontend/markdown.js";

const text = (value) => ({ kind: "text", text: value });
const kinds = (source) => parseMarkdown(source).map((block) => block.kind);

test("a fence closes on its own mark, at least as long, and runs to the end when left open", () => {
  assert.deepEqual(parseMarkdown("````js x\n```\n~~~~\n````` \nb"), [
    { kind: "code", lang: "js", text: "```\n~~~~" },
    { kind: "paragraph", children: [text("b")] },
  ]);
  assert.deepEqual(parseMarkdown("~~~\r\na\r\n"), [{ kind: "code", lang: "", text: "a\n" }]);
});

test("a heading drops a closing hash run only after a space, and keeps the raw text", () => {
  const read = (line) => {
    const [block] = parseMarkdown(line);
    return [block.level, block.text, block.children.map((node) => node.text).join("")];
  };
  assert.deepEqual(read("## a ##  "), [2, "a ##", "a"]);
  assert.deepEqual(read("# a#"), [1, "a#", "a#"]);
  assert.deepEqual(read("# ##"), [1, "##", "##"]);
  assert.deepEqual(read("   ######\ta # #"), [6, "a # #", "a #"]);
  assert.deepEqual(read("#"), [1, "", ""]);
  assert.deepEqual(headings(parseMarkdown("#\n# b")), ["b"]);
  assert.deepEqual(kinds("####### a\n    # b"), ["paragraph"]);
});

test("a table takes every line with a pipe, pads and cuts its rows, and keeps escaped pipes", () => {
  const [table, after] = parseMarkdown("a\\|b|c|\n:-|-:\n1\n");
  assert.deepEqual(table.header, [[text("a|b")], [text("c")]]);
  assert.deepEqual(table.rows, []);
  assert.equal(after.kind, "paragraph");
  const [rows] = parseMarkdown("|a|b|\n|-|\n|1|2|3|\n# x|\n\n|4|");
  assert.equal(rows.header.length, 2);
  assert.deepEqual(rows.rows.map((row) => row.length), [2, 2]);
  assert.deepEqual(kinds("a|\n---"), ["table"]);
  assert.deepEqual(kinds("x\n---"), ["paragraph", "rule"]);
  assert.deepEqual(kinds(`${"a|".repeat(33)}\n${"-|".repeat(33)}`), ["paragraph"]);
});

test("a table stops at the cell budget and a header past it is read as text", () => {
  const rows = "|1|\n".repeat(TABLE_CELLS_MAX);
  const blocks = parseMarkdown(`|h|\n|-|\n${rows}\n|h|\n|-|\n`);
  assert.equal(blocks[0].rows.length, TABLE_CELLS_MAX - 1);
  assert.deepEqual(blocks.slice(1).map((block) => block.kind), ["paragraph", "paragraph"]);
});

test("a list keeps one kind of marker and takes indented lines into the item above", () => {
  assert.deepEqual(parseMarkdown("- a\n  b\n* c\n      - - -\n1. d\ne"), [
    { kind: "list", ordered: false, items: [[text("a\nb")], [text("c")], [text("- -")]] },
    { kind: "list", ordered: true, items: [[text("d")]] },
    { kind: "paragraph", children: [text("e")] },
  ]);
  assert.deepEqual(kinds("- a\n\n  b\n-c"), ["list", "paragraph"]);
});

test("a quote and a paragraph end where another block starts", () => {
  assert.deepEqual(parseMarkdown("> a\n>b\nc\nd\n> e"), [
    { kind: "quote", children: [text("a\nb")] },
    { kind: "paragraph", children: [text("c\nd")] },
    { kind: "quote", children: [text("e")] },
  ]);
  assert.deepEqual(kinds("a\n***\nb\n```\n```\nc\n# d\ne\n1) f\ng\nh|\n-|"), [
    "paragraph", "rule", "paragraph", "code", "paragraph", "heading", "paragraph", "list", "paragraph", "table",
  ]);
});

test("links are gathered from every block once, in reading order", () => {
  const source = "[a](https://a.example) **[b](https://b.example)**\n\n|[c](https://c.example)|\n|-|\n|[a2](https://a.example)|\n\n- [d](https://d.example)";
  assert.deepEqual(markdownLinks(parseMarkdown(source)).map((link) => link.text), ["a", "b", "c", "d"]);
});
