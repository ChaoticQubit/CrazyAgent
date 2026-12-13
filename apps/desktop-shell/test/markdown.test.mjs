import assert from "node:assert/strict";
import test from "node:test";
import * as md from "../frontend/markdown.js";

test("headings, paragraphs, lists, rules and quotes parse into blocks", () => {
  const blocks = md.parseMarkdown("# Market\n\nFirst line\nsecond line\n\n- one\n* two\n\n1. first\n2) second\n\n---\n\n> quoted *text*\n\n###### Deep");
  assert.deepEqual(blocks.map((block) => block.kind), ["heading", "paragraph", "list", "list", "rule", "quote", "heading"]);
  assert.equal(blocks[0].level, 1);
  assert.equal(blocks[0].text, "Market");
  assert.deepEqual(blocks[1].children, [{ kind: "text", text: "First line\nsecond line" }]);
  assert.equal(blocks[2].ordered, false);
  assert.equal(blocks[2].items.length, 2);
  assert.equal(blocks[3].ordered, true);
  assert.equal(blocks[6].level, 6);
});

test("a code span closes only on a backtick run of its own length", () => {
  assert.deepEqual(md.parseInline("`a``b`"), [{ kind: "code", text: "a``b" }]);
  assert.deepEqual(md.parseInline("x ``` y `z`"), [{ kind: "text", text: "x ``` y " }, { kind: "code", text: "z" }]);
  assert.deepEqual(md.parseInline("` `` `"), [{ kind: "code", text: "``" }]);
  assert.deepEqual(md.parseInline("`  `"), [{ kind: "code", text: "  " }]);
  assert.deepEqual(md.parseInline("`a\nb`"), [{ kind: "code", text: "a b" }]);
});

test("a backtick run cut short by an escape stays text when no run of its new length follows", () => {
  assert.deepEqual(md.parseInline("\\``"), [{ kind: "text", text: "``" }]);
  assert.deepEqual(md.parseInline("a \\``b` c"), [{ kind: "text", text: "a `" }, { kind: "code", text: "b" }, { kind: "text", text: " c" }]);
});

test("fenced code keeps its text exactly and ignores markdown inside", () => {
  const blocks = md.parseMarkdown("```ts\nconst a = '<b>**x**</b>';\n\n# not heading\n```\nafter");
  assert.equal(blocks[0].kind, "code");
  assert.equal(blocks[0].lang, "ts");
  assert.equal(blocks[0].text, "const a = '<b>**x**</b>';\n\n# not heading");
  assert.equal(blocks[1].kind, "paragraph");
  const unclosed = md.parseMarkdown("```\nopen");
  assert.deepEqual(unclosed, [{ kind: "code", lang: "", text: "open" }]);
});

test("a fence closes only on its own marker at least as long, at three spaces of indent or less", () => {
  assert.deepEqual(md.parseMarkdown("````\nouter\n```\nstill\n````\nafter"), [
    { kind: "code", lang: "", text: "outer\n```\nstill" },
    { kind: "paragraph", children: [{ kind: "text", text: "after" }] },
  ]);
  assert.deepEqual(md.parseMarkdown("```\na\n    ```\nb\n```"), [{ kind: "code", lang: "", text: "a\n    ```\nb" }]);
  assert.deepEqual(md.parseMarkdown("    ```\nx"), [{ kind: "paragraph", children: [{ kind: "text", text: "    ```\nx" }] }]);
});

test("heading sections list every heading in order for saving one section", () => {
  assert.deepEqual(md.headings(md.parseMarkdown("# Top\ntext\n## Who pays\n### Notes\n```\n# fake\n```")), ["Top", "Who pays", "Notes"]);
});

test("emphasis keeps its opener and closer rules", () => {
  const inline = (source) => md.parseMarkdown(source)[0].children;
  assert.deepEqual(inline("*a* b"), [{ kind: "em", children: [{ kind: "text", text: "a" }] }, { kind: "text", text: " b" }]);
  assert.deepEqual(inline("*a *b*"), [{ kind: "text", text: "*a " }, { kind: "em", children: [{ kind: "text", text: "b" }] }]);
  assert.deepEqual(inline("*a **b* c"), [{ kind: "text", text: "*a *" }, { kind: "em", children: [{ kind: "text", text: "b" }] }, { kind: "text", text: " c" }]);
  assert.deepEqual(inline("**a ** b**"), [{ kind: "strong", children: [{ kind: "text", text: "a ** b" }] }]);
  assert.deepEqual(inline("__a__b__ c__"), [{ kind: "strong", children: [{ kind: "text", text: "a__b" }] }, { kind: "text", text: " c__" }]);
  assert.deepEqual(inline("_a_b_ c"), [{ kind: "em", children: [{ kind: "text", text: "a_b" }] }, { kind: "text", text: " c" }]);
  assert.deepEqual(inline("*a b"), [{ kind: "text", text: "*a b" }]);
  assert.deepEqual(inline("[[x](https://a.example)"), [{ kind: "text", text: "[" }, { kind: "link", href: "https://a.example", children: [{ kind: "text", text: "x" }] }]);
  assert.deepEqual(inline("``a` b``"), [{ kind: "code", text: "a` b" }]);
  assert.deepEqual(inline("see https://a.example/x_(y)). next"), [{ kind: "text", text: "see " }, { kind: "link", href: "https://a.example/x_(y)", children: [{ kind: "text", text: "https://a.example/x_(y)" }] }, { kind: "text", text: "). next" }]);
});

test("headings keep their closing-hash and empty-text rules", () => {
  assert.deepEqual(md.parseMarkdown("# Title ##")[0].children, [{ kind: "text", text: "Title" }]);
  assert.deepEqual(md.parseMarkdown("## a ## ##  ")[0].children, [{ kind: "text", text: "a ##" }]);
  assert.deepEqual(md.parseMarkdown("# #")[0].children, [{ kind: "text", text: "#" }]);
  assert.deepEqual(md.parseMarkdown("#")[0].children, []);
  assert.deepEqual(md.parseMarkdown("###   ")[0].children, []);
  assert.deepEqual(md.parseMarkdown("   #\tTabbed\t#\t")[0].children, [{ kind: "text", text: "Tabbed" }]);
  assert.equal(md.parseMarkdown("####### seven")[0].kind, "paragraph");
  assert.equal(md.parseMarkdown("#nospace")[0].kind, "paragraph");
  assert.equal(md.parseMarkdown("    # four spaces")[0].kind, "paragraph");
  assert.deepEqual(md.parseMarkdown("-   spaced item\n+ next")[0].items, [[{ kind: "text", text: "spaced item" }], [{ kind: "text", text: "next" }]]);
  assert.equal(md.parseMarkdown("-nospace")[0].kind, "paragraph");
});

test("emphasis runs pair as CommonMark's process_emphasis does, so strong and em nest", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const strong = (...children) => ({ kind: "strong", children });
  assert.deepEqual(md.parseInline("***a* b**"), [strong(em(text("a")), text(" b"))]);
  assert.deepEqual(md.parseInline("*a **b***"), [em(text("a "), strong(text("b")))]);
  assert.deepEqual(md.parseInline("*a**b*"), [em(text("a**b"))]);
  assert.deepEqual(md.parseInline("**a*b**"), [strong(text("a*b"))]);
  assert.deepEqual(md.parseInline("*foo**bar**baz*"), [em(text("foo"), strong(text("bar")), text("baz"))]);
  assert.deepEqual(md.parseInline("*foo**bar*"), [em(text("foo**bar"))]);
  assert.deepEqual(md.parseInline("***both***"), [em(strong(text("both")))]);
  assert.deepEqual(md.parseInline("___both___"), [em(strong(text("both")))]);
  assert.deepEqual(md.parseInline("***a** b*"), [em(strong(text("a")), text(" b"))]);
  assert.deepEqual(md.parseInline("**a *b***"), [strong(text("a "), em(text("b")))]);
  assert.deepEqual(md.parseInline("***a***b"), [em(strong(text("a"))), text("b")]);
  assert.deepEqual(md.parseInline("a***b***c"), [text("a"), em(strong(text("b"))), text("c")]);
  assert.deepEqual(md.parseInline("****a****"), [strong(strong(text("a")))]);
  assert.deepEqual(md.parseInline("**a _b*c_ d*"), [text("*"), em(text("a "), em(text("b*c")), text(" d"))]);
  assert.deepEqual(md.parseInline("*a***b**"), [em(text("a")), strong(text("b"))]);
  assert.deepEqual(md.parseInline("***see https://a.dev/x*y***"),
    [em(strong(text("see "), { kind: "link", href: "https://a.dev/x*y", children: [text("https://a.dev/x*y")] }))]);
  assert.deepEqual(md.parseInline("*a _b *c _d *e* d_ c* b_ a*"), [em(text("a "), em(text("b "), em(text("c "), em(text("d *e* d")), text(" c")), text(" b")), text(" a"))]);
  assert.deepEqual(md.parseInline("*a _b *c _d [x](<https://e.dev/)d_> c* b_ a*"),
    [em(text("a "), em(text("b "), em(text("c _d [x]("), { kind: "link", href: "https://e.dev/)d_", children: [text("https://e.dev/)d_")] }, text(" c")), text(" b")), text(" a"))]);
});

test("a symbol outside ASCII flanks emphasis as a letter does, as cmark-gfm reads it", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  assert.deepEqual(md.parseInline("a*★b*"), [text("a"), em(text("★b"))]);
  assert.deepEqual(md.parseInline("*★*"), [em(text("★"))]);
  assert.deepEqual(md.parseInline("a_★b_"), [text("a_★b_")]);
  assert.deepEqual(md.parseInline("**$**x"), [text("**$**x")]);
  assert.deepEqual(md.parseInline("*£*bravo."), [em(text("£")), text("bravo.")]);
});

test("emphasis flanking reads CommonMark whitespace: Zs, tab, line feed, form feed and carriage return", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  assert.deepEqual(md.parseInline("* a *"), [text("* a *")]);
  assert.deepEqual(md.parseInline("*\u00a0a\u00a0*"), [text("*\u00a0a\u00a0*")]);
  assert.deepEqual(md.parseInline("*\ufeffx*"), [em(text("\ufeffx"))]);
  assert.deepEqual(md.parseInline("*\u000bx*"), [em(text("\u000bx"))]);
  assert.deepEqual(md.parseInline("*\u2028x*"), [em(text("\u2028x"))]);
});

test("pipe tables parse header and rows with inline content", () => {
  const blocks = md.parseMarkdown("| Name | Price |\n|:---|---:|\n| **Acme** | $5 \\| month |\n| Beta |\n\nafter");
  assert.equal(blocks[0].kind, "table");
  assert.deepEqual(blocks[0].header, [[{ kind: "text", text: "Name" }], [{ kind: "text", text: "Price" }]]);
  assert.deepEqual(blocks[0].rows[0][0], [{ kind: "strong", children: [{ kind: "text", text: "Acme" }] }]);
  assert.deepEqual(blocks[0].rows[0][1], [{ kind: "text", text: "$5 | month" }]);
  assert.deepEqual(blocks[0].rows[1], [[{ kind: "text", text: "Beta" }], []]);
  assert.equal(blocks[1].kind, "paragraph");
});

test("heading sections list every heading in order", () => {
  assert.deepEqual(md.headings(md.parseMarkdown("# Top\ntext\n## Who pays\n### Notes\n```\n# fake\n```")), ["Top", "Who pays", "Notes"]);
});

test("huge input stays bounded to MARKDOWN_CHARS_MAX characters", () => {
  const blocks = md.parseMarkdown("line\n".repeat(300000));
  const text = blocks.map((block) => block.kind === "paragraph" ? block.children.map((c) => c.text ?? "").join("") : "").join("");
  assert.ok(text.length <= md.MARKDOWN_CHARS_MAX + 100);
});

const WIDE_HEAD = `|${Array.from({ length: 32 }, (_, at) => ` c${at} |`).join("")}\n|${"---|".repeat(32)}`;
const cellsOf = (blocks) => blocks.reduce((sum, block) => block.kind === "table" ? sum + block.header.length + block.rows.reduce((rows, row) => rows + row.length, 0) : sum, 0);

test("a table keeps its header and pads short rows with empty cells", () => {
  const [table] = md.parseMarkdown("| a | b | c |\n|---|---|---|\n| 1 |\n| 1 | 2 | 3 | 4 |");
  assert.equal(table.header.length, 3);
  assert.deepEqual(table.rows.map((row) => row.length), [3, 3]);
  assert.deepEqual(table.rows[0][1], []);
});

test("a table that fills the whole cell budget is kept whole, and the next row ends it as text", () => {
  const rowsFit = (md.TABLE_CELLS_MAX - 32) / 32;
  const fit = md.parseMarkdown(`${WIDE_HEAD}\n${"|\n".repeat(rowsFit)}`);
  assert.deepEqual(fit.map((block) => block.kind), ["table"]);
  assert.equal(fit[0].rows.length, rowsFit);
  assert.equal(cellsOf(fit), md.TABLE_CELLS_MAX);
  const over = md.parseMarkdown(`${WIDE_HEAD}\n${"|\n".repeat(rowsFit)}| leftover |`);
  assert.deepEqual(over.map((block) => block.kind), ["table", "paragraph"]);
  assert.equal(over[0].rows.length, rowsFit);
  assert.deepEqual(over[1].children, [{ kind: "text", text: "| leftover |" }]);
});

test("500k short rows under a 32 column header draw at most the cell budget and keep the rest as text", () => {
  const source = `${WIDE_HEAD}\n${"|\n".repeat(1000)}| tailmark |\n${"|\n".repeat(600000)}`;
  const started = performance.now();
  const blocks = md.parseMarkdown(source);
  const elapsed = performance.now() - started;
  assert.ok(cellsOf(blocks) <= md.TABLE_CELLS_MAX);
  assert.ok(blocks.slice(1).some((block) => block.kind === "paragraph" && JSON.stringify(block.children).includes("tailmark")));
  assert.ok(elapsed < 2000, `parse took ${elapsed} ms`);
});
