import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import "./load-source.mjs";
import { bundle, withPage } from "./browser.mjs";

const md = await import("../src/render/markdown.tsx");
const linksFixture = await bundle(new URL("./fixtures/markdown-links.mjs", import.meta.url).pathname);

const render = (source) => renderToStaticMarkup(createElement(md.MarkdownView, { source, onOpenLink: () => {} }));

const cpuMs = (run) => {
  const started = process.cpuUsage();
  const result = run();
  const used = process.cpuUsage(started);
  return { result, ms: (used.user + used.system) / 1000 };
};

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

test("inline code, strong, emphasis and links parse without nesting surprises", () => {
  assert.deepEqual(md.parseInline("a `b *c*` **d _e_** [f](https://x.dev/a_(b)) g"), [
    { kind: "text", text: "a " },
    { kind: "code", text: "b *c*" },
    { kind: "text", text: " " },
    { kind: "strong", children: [{ kind: "text", text: "d " }, { kind: "em", children: [{ kind: "text", text: "e" }] }] },
    { kind: "text", text: " " },
    { kind: "link", href: "https://x.dev/a_(b)", children: [{ kind: "text", text: "f" }] },
    { kind: "text", text: " g" },
  ]);
  assert.deepEqual(md.parseInline("snake_case_name and 2 * 3 * 4"), [{ kind: "text", text: "snake_case_name and 2 * 3 * 4" }]);
  assert.deepEqual(md.parseInline("see https://example.com/page."), [
    { kind: "text", text: "see " },
    { kind: "link", href: "https://example.com/page", children: [{ kind: "text", text: "https://example.com/page" }] },
    { kind: "text", text: "." },
  ]);
  assert.deepEqual(md.parseInline("\\*not em\\*"), [{ kind: "text", text: "*not em*" }]);
});

test("a code span closes only on a backtick run of its own length", () => {
  assert.deepEqual(md.parseInline("`a``b`"), [{ kind: "code", text: "a``b" }]);
  assert.deepEqual(md.parseInline("x ``` y `z`"), [{ kind: "text", text: "x ``` y " }, { kind: "code", text: "z" }]);
  assert.deepEqual(md.parseInline("` `` `"), [{ kind: "code", text: "``" }]);
  assert.deepEqual(md.parseInline("`  `"), [{ kind: "code", text: "  " }]);
  assert.deepEqual(md.parseInline("`a\nb`"), [{ kind: "code", text: "a b" }]);
});

test("a code span binds before emphasis and link brackets, and an escape closes nothing, as CommonMark has it", () => {
  const text = (value) => ({ kind: "text", text: value });
  const code = (value) => ({ kind: "code", text: value });
  assert.deepEqual(md.parseInline("*a`*`b*"), [{ kind: "em", children: [text("a"), code("*"), text("b")] }]);
  assert.deepEqual(md.parseInline("**a`**`b**"), [{ kind: "strong", children: [text("a"), code("**"), text("b")] }]);
  assert.deepEqual(md.parseInline("*foo`*`"), [text("*foo"), code("*")]);
  assert.deepEqual(md.parseInline("*a `*`*"), [{ kind: "em", children: [text("a "), code("*")] }]);
  assert.deepEqual(md.parseInline("*a`b*c`"), [text("*a"), code("b*c")]);
  assert.deepEqual(md.parseInline("[not a `link](/foo`)"), [text("[not a "), code("link](/foo"), text(")")]);
  assert.deepEqual(md.parseInline("[a`]`b](https://x.dev/)"), [{ kind: "link", href: "https://x.dev/", children: [text("a"), code("]"), text("b")] }]);
  assert.deepEqual(md.parseInline("*a <https://x.dev/*> b*"), [{ kind: "em", children: [text("a "), { kind: "link", href: "https://x.dev/*", children: [text("https://x.dev/*")] }, text(" b")] }]);
  assert.deepEqual(md.parseInline("*a\\*"), [text("*a*")]);
  assert.deepEqual(md.parseInline("[a](https://x.dev/`) *b* `c`"), [{ kind: "link", href: "https://x.dev/`", children: [text("a")] }, text(" "), { kind: "em", children: [text("b")] }, text(" "), code("c")]);
  assert.deepEqual(md.parseInline("<https://x.dev/`> *b* `c`"), [{ kind: "link", href: "https://x.dev/`", children: [text("https://x.dev/`")] }, text(" "), { kind: "em", children: [text("b")] }, text(" "), code("c")]);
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

test("pipe tables parse header and rows with inline content", () => {
  const blocks = md.parseMarkdown("| Name | Price |\n|:---|---:|\n| **Acme** | $5 \\| month |\n| Beta |\n\nafter");
  assert.equal(blocks[0].kind, "table");
  assert.deepEqual(blocks[0].header, [[{ kind: "text", text: "Name" }], [{ kind: "text", text: "Price" }]]);
  assert.deepEqual(blocks[0].rows[0][0], [{ kind: "strong", children: [{ kind: "text", text: "Acme" }] }]);
  assert.deepEqual(blocks[0].rows[0][1], [{ kind: "text", text: "$5 | month" }]);
  assert.deepEqual(blocks[0].rows[1], [[{ kind: "text", text: "Beta" }], []]);
  assert.equal(blocks[1].kind, "paragraph");
  const markup = render("| A | B |\n|---|---|\n| 1 | 2 |");
  assert.match(markup, /<table>.*<th>A<\/th>.*<td>1<\/td>.*<\/table>/s);
});

test("only http and https links become anchors", () => {
  assert.equal(md.safeHref("https://example.com/a?b=1#c"), "https://example.com/a?b=1#c");
  assert.equal(md.safeHref("http://127.0.0.1:8080/x"), "http://127.0.0.1:8080/x");
  for (const url of ["javascript:alert(1)", "JaVaScRiPt:alert(1)", " javascript:alert(1)", "java\tscript:alert(1)", "data:text/html,<script>alert(1)</script>",
    "vbscript:msgbox", "file:///etc/passwd", "/relative", "#frag", "mailto:a@b.c", "https://exa mple.com", "https://a.com/\u0000x", ""]) {
    assert.equal(md.safeHref(url), null, url);
  }
});

test("a bare URL longer than the link limit draws whole as plain text, never as a link to its start", () => {
  const exact = "https://a.example/" + "a".repeat(2030);
  const link = (url) => ({ kind: "link", href: url, children: [{ kind: "text", text: url }] });
  assert.equal(exact.length, 2048);
  assert.deepEqual(md.parseInline(exact), [link(exact)]);
  assert.deepEqual(md.parseInline(`${exact} next`), [link(exact), { kind: "text", text: " next" }]);
  for (const text of [`${exact}a`, `${exact}. next`, `see (${exact}${"a".repeat(1000)}) now`, `${exact}${"a".repeat(1000)}/https://evil.example/x`,
    `<${exact}${"a".repeat(1000)}>`]) {
    assert.deepEqual(md.parseInline(text), [{ kind: "text", text }], text.slice(-24));
  }
  assert.ok(!render(`${exact}a`).includes("<a "));
});

test("an XSS attempt renders as inert text", () => {
  const attack = [
    "<script>alert('x')</script>",
    "<img src=x onerror=alert(1)>",
    "[click](javascript:alert(1))",
    "[data](data:text/html;base64,PHNjcmlwdD4=)",
    "[quote](https://ok.dev/\" onmouseover=\"alert(1))",
    "<a href=\"javascript:alert(1)\">a</a>",
    "**<iframe src=https://evil.dev>**",
    "| <svg onload=alert(1)> | x |\n|---|---|\n| y | z |",
    "```\n</code><script>alert(2)</script>\n```",
  ].join("\n\n");
  const markup = render(attack);
  assert.doesNotMatch(markup, /<(?:script|img|iframe|svg|object|embed|style)\b/i);
  assert.doesNotMatch(markup, /<[^>]*\son[a-z]+\s*=/i);
  assert.doesNotMatch(markup, /<[^>]*(?:href|src)="(?:javascript|data|vbscript):/i);
  const tags = new Set([...markup.matchAll(/<([a-z0-9]+)\b/gi)].map((match) => match[1].toLowerCase()));
  for (const tag of tags) assert.ok(["div", "p", "a", "strong", "em", "code", "pre", "table", "thead", "tbody", "tr", "th", "td"].includes(tag), tag);
  assert.match(markup, /&lt;script&gt;alert/);
  assert.match(markup, /&lt;img src=x onerror=alert\(1\)&gt;/);
  assert.match(markup, /click/);
  assert.doesNotMatch(markup, /href="[^"]*javascript/i);
  const anchors = [...markup.matchAll(/<a\b[^>]*href="([^"]*)"/g)].map((match) => match[1]);
  for (const href of anchors) assert.match(href, /^https?:\/\//);
});

test("links render as safe anchors and the sources list holds each link once", () => {
  const source = "See [Acme](https://acme.dev) and https://beta.dev/x.\n\n- [Acme again](https://acme.dev)\n- [bad](javascript:x)";
  const markup = render(source);
  assert.match(markup, /<a href="https:\/\/acme.dev" title="https:\/\/acme.dev" target="_blank" rel="noopener noreferrer">Acme<\/a>/);
  assert.deepEqual(md.markdownLinks(md.parseMarkdown(source)), [
    { href: "https://acme.dev", text: "Acme" },
    { href: "https://beta.dev/x", text: "https://beta.dev/x" },
  ]);
});

test("control and bidi characters are shown as visible escapes", () => {
  const markup = render("name\u202etxt.exe and \u0007bell");
  assert.match(markup, /\\u202e/);
  assert.match(markup, /\\u0007/);
  assert.doesNotMatch(markup, /[\u202e\u0007]/u);
});

test("heading sections list every heading in order for saving one section", () => {
  assert.deepEqual(md.headings(md.parseMarkdown("# Top\ntext\n## Who pays\n### Notes\n```\n# fake\n```")), ["Top", "Who pays", "Notes"]);
});

test("huge or deeply nested input stays bounded", () => {
  const deep = "*".repeat(5000) + "x" + "*".repeat(5000);
  const { ms } = cpuMs(() => {
    md.parseMarkdown(deep);
    md.parseMarkdown("[".repeat(20000));
    md.parseMarkdown("| a ".repeat(2000) + "\n" + "|---".repeat(2000));
  });
  assert.ok(ms < 2000);
  const long = "line\n".repeat(300000);
  const blocks = md.parseMarkdown(long);
  const text = blocks.map((block) => block.kind === "paragraph" ? block.children.map((c) => c.text ?? "").join("") : "").join("");
  assert.ok(text.length <= md.MARKDOWN_CHARS_MAX + 100);
});

test("the renderer never injects raw HTML", () => {
  for (const file of ["markdown.tsx", "inline.ts", "extent.ts", "url.ts"]) {
    const source = readFileSync(new URL(`../src/render/${file}`, import.meta.url), "utf8");
    assert.doesNotMatch(source, /dangerouslySetInnerHTML|innerHTML/, file);
  }
});

test("the inline parser imports nothing from the block renderer", () => {
  for (const [file, above] of [["inline.ts", "markdown"], ["extent.ts", "markdown|inline"], ["url.ts", "markdown|inline|extent"]]) {
    const source = readFileSync(new URL(`../src/render/${file}`, import.meta.url), "utf8");
    assert.doesNotMatch(source, new RegExp(`["']\\./(?:${above})(?:\\.tsx?)?["']`, "u"), file);
  }
});

test("heading and list lines that never match parse in linear time", () => {
  for (const source of ["#" + " ".repeat(16000) + "\u2028", "-" + " ".repeat(200000) + "\u2028", "1." + "\t".repeat(200000) + "\u2029"]) {
    const { result: blocks, ms } = cpuMs(() => md.parseMarkdown(source));
    assert.ok(ms < 1000, `${JSON.stringify(source.slice(0, 3))} took ${ms} ms`);
    assert.equal(blocks.length, 1);
  }
});

test("a full-size line of openers that never close parses inline in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  let ticks = "";
  for (let run = 1500; ticks.length < size - run - 1 && run > 0; run -= 1) ticks += "`".repeat(run) + " ";
  const sources = [fill("*a "), fill("**a "), fill("_a "), fill("__a "), fill("***a "), "[".repeat(size - 1) + "]", "<".repeat(size - 1) + ">", ticks,
    "[".repeat(size - 3000) + "](" + "x".repeat(2990), fill("http://a" + ")".repeat(2040) + " "), "[".repeat(size / 2) + "`]` ".repeat(size / 8), fill("[`"),
    "[".repeat(size), fill("[a]"), "*".repeat(size), fill("***a")];
  for (const source of sources) {
    assert.ok(source.length <= size);
    const { result: blocks, ms } = cpuMs(() => md.parseMarkdown(source));
    assert.ok(ms < 1500, `${JSON.stringify(source.slice(0, 5))} took ${Math.round(ms)} ms`);
    assert.equal(blocks.length, 1);
  }
});

test("a full-size paragraph of [ ]( openers parses and renders in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit, length) => unit.repeat(Math.ceil(length / unit.length)).slice(0, length);
  const plain = fill("[](", size);
  const nested = "*a _b **c __d " + fill("[](", size - 28) + " d__ c** b_ a*";
  const runs = [cpuMs(() => md.parseMarkdown(plain)), cpuMs(() => render(plain)), cpuMs(() => md.parseMarkdown(nested))];
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `parse, render and nested parse took ${took.join(", ")} ms`);
  assert.ok(nested.length === size && runs[0].result.length === 1 && runs[2].result.length === 1);
});

test("a link destination closes on the parenthesis a walk from its opener finds", () => {
  const punctuation = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";
  const title = (text, at) => {
    let end = -1;
    let [plain, escaped] = [true, false];
    for (let index = at + 1; index < text.length && (plain || escaped) && !(text[index] === "\n" && text[index - 1] === "\n"); index += 1) {
      const char = text[index];
      if (plain && char === ")") end = index;
      [plain, escaped] = [(escaped && punctuation.includes(char)) || (plain && char !== "(" && char !== ")"), plain && char === "\\"];
    }
    return end;
  };
  const after = (text, at) => {
    if (text[at + 1] !== "(") return text[at + 1] === ")" ? at + 1 : -1;
    let index = title(text, at + 1) + 1;
    if (index > 0 && text[index] === "\n") index += 1;
    return index > 0 && text[index] === ")" ? index : -1;
  };
  const walk = (text, open) => {
    let depth = 0;
    for (let index = open; index < text.length && index - open <= 2048 + 256; index += 1) {
      const char = text[index];
      if (char === "\n") {
        const end = after(text, index);
        return { end: end - open <= 2048 + 256 ? end : -1, target: text.slice(open + 1, index) };
      }
      if (char === "\\" && text[index + 1] !== undefined && punctuation.includes(text[index + 1])) index += 1;
      else if (char === "(") depth += 1;
      else if (char === ")") {
        depth -= 1;
        if (depth === 0) return { end: index, target: text.slice(open + 1, index) };
      }
    }
    return { end: -1 };
  };
  const strings = (units, longest) => {
    const all = [""];
    for (let at = 0; all[at].length < longest; at += 1) for (const unit of units) all.push(all[at] + unit);
    return all;
  };
  const core = "[x](https://e.dev/";
  const check = (before, rest) => {
    const text = before + core + rest;
    const { end, target } = walk(text, before.length + 3);
    const out = md.parseInline(text);
    assert.ok(before === "" || (out[0].kind === "text" && out[0].text.startsWith(before)), JSON.stringify(text));
    const first = before === "" ? out[0] : out[0].text === before ? out[1] : { kind: "text", text: out[0].text.slice(before.length) };
    if (end < 0) return assert.ok(first.kind === "text" && first.text.startsWith("[x]("), JSON.stringify(text));
    const unescape = (value) => value.replace(/\\(.)/gsu, (escape, next) => punctuation.includes(next) ? next : escape);
    const href = md.safeHref(unescape(target));
    if (!href) return assert.ok(first.kind === "text" && first.text.startsWith("x"), JSON.stringify(text));
    assert.deepEqual(first, { kind: "link", href, children: [{ kind: "text", text: "x" }] }, JSON.stringify(text));
    const tail = text.slice(end + 1);
    const trailing = tail.includes("[") ? md.parseInline(tail) : tail === "" ? [] : [{ kind: "text", text: unescape(tail) }];
    assert.deepEqual(out.slice(out.indexOf(first) + 1), trailing, JSON.stringify(text));
  };
  const units = ["(", ")", "\\", "[", "]", "\n", "a"];
  let count = 0;
  for (const rest of strings(units, 6)) count += (check("", rest), 1);
  for (const before of ["(", "a)", "(\n"]) for (const rest of strings(units, 4)) count += (check(before, rest), 1);
  for (const rest of ["a".repeat(2288) + ")", "a".repeat(2289) + ")", "a".repeat(2290) + ")", "a".repeat(2289) + "\\))",
    "(" + "a".repeat(2287) + "))", "a".repeat(2000) + "\n)"]) count += (check("", rest), 1);
  assert.equal(count, 137257 + 3 * 2801 + 6);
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

test("no emphasis closes inside a link destination or a bare URL, so emphasis around one keeps the link", () => {
  const link = (href, text = href) => ({ kind: "link", href, children: [{ kind: "text", text }] });
  const em = (...children) => [{ kind: "em", children }];
  assert.deepEqual(md.parseInline("*https://a.dev/x*"), em(link("https://a.dev/x")));
  assert.deepEqual(md.parseInline("_[a](b_c)_"), em({ kind: "text", text: "a" }));
  assert.deepEqual(md.parseInline("*a `https://a.dev/x*y` b*"), em({ kind: "text", text: "a " }, { kind: "code", text: "https://a.dev/x*y" }, { kind: "text", text: " b" }));
  assert.deepEqual(md.parseInline("*[see https://a.dev/x](https://b.dev/)*z*"), [{ kind: "text", text: "*" }, link("https://b.dev/", "see https://a.dev/x"), ...em({ kind: "text", text: "z" })]);
  assert.deepEqual(md.parseInline("*[docs](https://example.com/a*b)*"), em(link("https://example.com/a*b", "docs")));
  assert.deepEqual(md.parseInline("*see https://a.dev/x*y here*"), em({ kind: "text", text: "see " }, link("https://a.dev/x*y"), { kind: "text", text: " here" }));
  assert.deepEqual(md.parseInline("**[a](b**c)**"), [{ kind: "strong", children: [{ kind: "text", text: "a" }] }]);
  const long = `https://a.example/${"a".repeat(2030)}*${"a".repeat(100)}`;
  assert.deepEqual(md.parseInline(`*see ${long} here*`), em({ kind: "text", text: `see ${long} here` }));
  const full = "*https://a.dev/x*y ".repeat(Math.floor(md.MARKDOWN_CHARS_MAX / 19));
  const { result: blocks, ms } = cpuMs(() => md.parseMarkdown(full));
  assert.ok(ms < 1500, `took ${Math.round(ms)} ms`);
  assert.equal(blocks.length, 1);
});

test("link labels pair their brackets innermost first, and a link voids the labels around it", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href, ...children) => ({ kind: "link", href, children: children.length ? children : [text(href)] });
  assert.deepEqual(md.parseInline("[a \\] b](https://a.dev/)"), [link("https://a.dev/", text("a ] b"))]);
  assert.deepEqual(md.parseInline("[a `]` b](https://a.dev/)"), [link("https://a.dev/", text("a "), { kind: "code", text: "]" }, text(" b"))]);
  assert.deepEqual(md.parseInline("[API [v2]](https://a.dev/)"), [link("https://a.dev/", text("API [v2]"))]);
  assert.deepEqual(md.parseInline("[a [b](https://b.dev/) c](https://a.dev/)"), [text("[a "), link("https://b.dev/", text("b")), text(" c]("), link("https://a.dev/"), text(")")]);
  assert.deepEqual(md.parseInline("[a [b](https://a.dev/)"), [text("[a "), link("https://a.dev/", text("b"))]);
  assert.deepEqual(md.parseInline("*[API [v2]](https://a.dev/x*y)*"), [{ kind: "em", children: [link("https://a.dev/x*y", text("API [v2]"))] }]);
  assert.deepEqual(md.parseInline('*[API [v2]](https://a.dev/ "a*b")*'), [{ kind: "em", children: [link("https://a.dev/", text("API [v2]"))] }]);
  assert.deepEqual(md.parseInline("[[[[[a]]]]](https://x.dev/)"), [link("https://x.dev/", text("[[[[a]]]]"))]);
  assert.deepEqual(md.parseInline("[https://a.dev/x[y](https://b.dev/)"), [text("[https://a.dev/x"), link("https://b.dev/", text("y"))]);
});

test("a bare URL reads whole before any bracket in it, and links only where no bracket is open", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("https://a.dev/x[y and `code` here"), [link("https://a.dev/x[y"), text(" and "), { kind: "code", text: "code" }, text(" here")]);
  assert.deepEqual(md.parseInline("https://a.dev/x[y *b* https://c.dev/p*q"), [link("https://a.dev/x[y"), text(" "), { kind: "em", children: [text("b")] }, text(" "), link("https://c.dev/p*q")]);
  assert.deepEqual(md.parseInline("https://a.dev/x[y and ](see `code`)"), [link("https://a.dev/x[y"), text(" and ](see "), { kind: "code", text: "code" }, text(")")]);
  assert.deepEqual(md.parseInline("*see https://a.dev/x[y and https://c.dev/p*q here*"),
    [{ kind: "em", children: [text("see "), link("https://a.dev/x[y"), text(" and "), link("https://c.dev/p*q"), text(" here")] }]);
});

test("a link destination skips escaped parentheses and decodes its escapes", () => {
  const link = (href, label) => ({ kind: "link", href, children: [{ kind: "text", text: label }] });
  assert.deepEqual(md.parseInline("[d](https://e.com/a\\b)"), [link("https://e.com/a\\b", "d")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/a\\)b)"), [link("https://example.com/a)b", "docs")]);
  assert.deepEqual(md.parseInline("[d](https://e.com/a\\(b)"), [link("https://e.com/a(b", "d")]);
  assert.deepEqual(md.parseInline("[d](https://e.com/a\\\\)"), [link("https://e.com/a\\", "d")]);
  assert.deepEqual(md.parseInline("*[d](https://e.com/a\\)*b)*"), [{ kind: "em", children: [link("https://e.com/a)*b", "d")] }]);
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

test("a link whose text looks like a URL on another host names the target host; other links do not", () => {
  assert.equal(md.linkTargetHost("https://docs.example", "https://other.example/page"), "other.example");
  assert.equal(md.linkTargetHost("docs.example.com/guide", "https://evil.example/login"), "evil.example");
  assert.equal(md.linkTargetHost(" acme.dev ", "https://acme.dev.evil.example/"), "acme.dev.evil.example");
  assert.equal(md.linkTargetHost("acme.dev", "https://acme.dev@evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("\u0430pple.com", "https://apple.com/"), "apple.com");
  assert.equal(md.linkTargetHost("https://acme.dev/a", "https://acme.dev/b?c=1"), null);
  assert.equal(md.linkTargetHost("ACME.dev", "https://acme.dev/"), null);
  assert.equal(md.linkTargetHost("acme.dev", "https://www.acme.dev/"), null);
  assert.equal(md.linkTargetHost("https://www.acme.dev", "https://acme.dev/"), null);
  assert.equal(md.linkTargetHost("the docs", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("version 1.2", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("", "https://other.example/"), null);
});

test("URL text in brackets, quotes or before punctuation still names another host, and URL text that cannot be read asks", () => {
  assert.equal(md.linkTargetHost("github.com.", "https://evil.example/login"), "evil.example");
  assert.equal(md.linkTargetHost("(https://github.com/login)", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("<github.com>,", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("“github.com”", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("( github.com )", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("https://github.com:99999", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("https://github.com:99999", "https://github.com/"), "github.com", "text that cannot be read as a URL never passes as the target");
  assert.equal(md.linkTargetHost(`github.com/${"a".repeat(3000)}`, "https://evil.example/"), "evil.example", "long URL text is checked by its start");
  assert.equal(md.linkTargetHost(`github.com/${"a".repeat(3000)}`, "https://github.com/a"), null);
  assert.equal(md.linkTargetHost("github.com.", "https://github.com/"), null);
  assert.equal(md.linkTargetHost("[acme.dev]", "https://www.acme.dev/"), null);
  assert.equal(md.linkTargetHost("the docs.", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("e.g.", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("(see below)", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("...", "https://other.example/"), null);
  assert.equal(md.linkTargetHost("github.com", "not a url"), null, "a target that is not a URL has no host to name");
});

test("URL text whose host ends in dots or an ideographic full stop, or holds an empty label after a scheme, still names that host", () => {
  const other = "https://other.example/";
  for (const text of ["https://docs.example./x", "docs.example./x", "https://docs.example.:8443/x", "https://docs.example。/x",
    "https://docs.example．/x", "https://docs.example../x", "http://1.2.3.4./x", "docs.example.", "https://docs..example/x"]) {
    assert.equal(md.linkTargetHost(text, other), "other.example", text);
  }
  assert.equal(md.linkTargetHost("https://docs.example./x", "https://docs.example/"), null);
  assert.equal(md.linkTargetHost("https://docs.example。/x", "https://docs.example./"), null);
  assert.equal(md.linkTargetHost("docs..example/x", other), null, "an empty label without a scheme or port names no host");
});

test("URL text with a scheme names its host whatever its shape, and with a port any host whose last label is not a number", () => {
  const other = "https://other.example/";
  for (const text of ["https://docs.a/help", "docs.a:8443/x", "https://docs.1/", "http://1.2.3/x", "http://2130706433/", "http://0x7f.1/",
    "https://a_b.example/", "https://docs%2eexample/", "https://a~b.example/", "a_b.example:8443/x"]) {
    assert.equal(md.linkTargetHost(text, other), "other.example", text);
  }
  assert.equal(md.linkTargetHost("https://docs.a/", "https://docs.a/"), null);
  assert.equal(md.linkTargetHost("http://2130706433/", "http://127.0.0.1/"), null, "hosts compare as the URL parser reads them");
  assert.equal(md.linkTargetHost("docs.a", other), null, "a one-letter last label without a scheme or port names no host");
});

test("URL text with a scheme names the whole host the parser reads, and closing punctuation after the URL is no part of it", () => {
  const other = "https://other.example/";
  for (const text of ["https://☃.example/", "https://💩.la/", "https://©.example/", "https://(docs)/x", "https://\"docs\"/x", "see https://☃.example/ here",
    `https://${"☃".repeat(3000)}.example/`]) {
    assert.equal(md.linkTargetHost(text, other), "other.example", text.slice(0, 40));
  }
  const github = "https://github.com/";
  for (const text of ["(https://github.com)", "“https://github.com”,", "https://github.com).", "<https://github.com>", "[https://github.com]",
    `https://github.com${")".repeat(3000)}`]) {
    assert.equal(md.linkTargetHost(text, github), null, text.slice(0, 40));
  }
  for (const text of ["the https:// prefix", "https://?q", "https://#x"]) {
    assert.equal(md.linkTargetHost(text, other), null, `a scheme with no host names no host: ${text}`);
  }
  assert.equal(md.linkTargetHost("https://./x", other), "other.example", "a special URL whose host is only dots asks");
  assert.equal(md.linkTargetHost("https://☃.example/", "https://xn--n3h.example/"), null, "hosts compare as the URL parser reads them");
  assert.equal(md.linkTargetHost("https://github.com@evil.example", github), "github.com", "a user name before @ is not the host");
  assert.equal(md.linkTargetHost("https://docs.example-/", "https://docs.example/"), "docs.example", "a host is read whole");
  assert.equal(md.linkTargetHost("https://docs.example)/x", "https://docs.example/"), "docs.example", "punctuation inside a host is part of it");
});

test("link text that names a host among other words asks when any named host differs from the target", () => {
  assert.equal(md.linkTargetHost("see example.com for details", "https://other.example/"), "other.example");
  assert.equal(md.linkTargetHost("the https://github.com/login page", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("docs at acme.dev, mirror at evil.example", "https://acme.dev/"), "acme.dev", "every named host must match");
  assert.equal(md.linkTargetHost("github.com,evil.example", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("github.com@evil.example", "https://github.com/"), "github.com");
  assert.equal(md.linkTargetHost("open https://github.com:99999 now", "https://github.com/"), "github.com");
  assert.equal(md.linkTargetHost("ｇｉｔｈｕｂ．ｃｏｍ", "https://evil.example/"), "evil.example", "full-width text names a host too");
  assert.equal(md.linkTargetHost("github。com", "https://evil.example/"), "evil.example", "an ideographic full stop is a dot in a host");
  assert.equal(md.linkTargetHost("github。com", "https://github.com/"), null);
  assert.equal(md.linkTargetHost("see github.com for details", "https://github.com/x"), null);
  assert.equal(md.linkTargetHost("read https://acme.dev/docs/index.html first", "https://www.acme.dev/docs"), null, "a file name in a URL path is not a host");
  assert.equal(md.linkTargetHost("read the guide, then e.g. section 1.2", "https://other.example/"), null);
  const many = (count) => Array.from({ length: count }, () => "acme.dev").join(" ");
  assert.equal(md.linkTargetHost(many(md.SHOWN_HOSTS_MAX), "https://acme.dev/"), null);
  assert.equal(md.linkTargetHost(many(md.SHOWN_HOSTS_MAX + 1), "https://acme.dev/"), "acme.dev", "text naming more hosts than are checked asks");
});

test("link text naming a local host or an IP address asks like any other host", () => {
  const evil = "https://evil.example/login";
  for (const text of ["localhost", "localhost:3000", "Open the app at http://localhost:3000", "http://intranet/wiki", "1.2.3.4", "http://127.0.0.1:8080",
    "[::1]", "http://[::1]:8080", "see [::1] here", "[docs.example]", "256.1.1.1"]) {
    assert.equal(md.linkTargetHost(text, evil), "evil.example", text);
  }
  assert.equal(md.linkTargetHost("http://localhost:3000", "http://localhost:5173/"), null);
  assert.equal(md.linkTargetHost("[0:0::1]", "http://[::1]:8080/"), null, "hosts compare as the URL parser reads them");
  assert.equal(md.linkTargetHost("1.2.3.4", "https://1.2.3.4/"), null);
  for (const text of ["meet at 10:30", "ratio 3:1", "step 2", "see below:", "note: done", "intranet", "2130706433"]) {
    assert.equal(md.linkTargetHost(text, evil), null, text);
  }
});

test("every link shows its target on hover", () => {
  const markup = render("[https://docs.example](https://other.example/x) and [docs](https://acme.dev/a)");
  assert.match(markup, /<a href="https:\/\/other.example\/x" title="https:\/\/other.example\/x" [^>]*>https:\/\/docs.example<\/a>/);
  assert.match(markup, /<a href="https:\/\/acme.dev\/a" title="https:\/\/acme.dev\/a" [^>]*>docs<\/a>/);
  assert.deepEqual(md.parseInline("[see https://a.example or <https://c.example> **now**](https://b.example)"), [{ kind: "link", href: "https://b.example", children: [
    { kind: "text", text: "see https://a.example or https://c.example " }, { kind: "strong", children: [{ kind: "text", text: "now" }] }] }]);
});

test("a Sources list shows each report link once with its target beside differing text, only when asked for", () => {
  const source = "[https://docs.example](https://other.example/x), [docs](https://acme.dev/a) and [docs again](https://acme.dev/a)";
  const listed = renderToStaticMarkup(createElement(md.MarkdownView, { source, sources: true, onOpenLink: () => {} }));
  const list = listed.slice(listed.indexOf('<section class="pj-sources"'));
  assert.match(list, /^<section class="pj-sources" aria-labelledby="pj-sources"><h3 id="pj-sources">Sources<\/h3><ol>/);
  assert.equal((list.match(/<li>/g) ?? []).length, 2);
  assert.match(list, /<a href="https:\/\/other.example\/x" [^>]*>https:\/\/docs.example<\/a><span class="pj-small pj-muted pj-mono"> https:\/\/other.example\/x<\/span>/);
  assert.match(list, /<a href="https:\/\/acme.dev\/a" [^>]*>docs<\/a><span class="pj-small pj-muted pj-mono"> https:\/\/acme.dev\/a<\/span>/);
  assert.doesNotMatch(render(source), /pj-sources/);
  const context = readFileSync(new URL("../src/screens/project/context.tsx", import.meta.url), "utf8");
  assert.match(context, /<MarkdownView source=\{text\} onOpenLink=\{open\} sources /, "the Context tab lists Sources through the reader");
  assert.doesNotMatch(context, /pj-sources|markdownLinks/, "the Context tab keeps no Sources list of its own that skips the ask");
});

test("a click on a Sources link whose URL text names another host asks first like the report link; other Sources open at once", async () => {
  const seen = await withPage(async ({ evaluate }) => {
    await evaluate(linksFixture);
    return evaluate(`(async () => {
      const tick = () => new Promise((done) => setTimeout(done, 0));
      const source = (text) => [...document.querySelectorAll(".pj-sources a")].find((anchor) => anchor.textContent === text);
      const button = (label) => [...document.querySelectorAll("dialog[open] button")].find((item) => item.textContent === label);
      Fixture.mount("[https://docs.example](https://other.example/x) and [the docs](https://third.example/)", true);
      const steps = {};
      source("https://docs.example").click(); await tick();
      steps.asked = Fixture.state();
      button("Cancel").click(); await tick();
      steps.cancelled = Fixture.state();
      source("https://docs.example").click(); await tick();
      button("Open").click(); await tick();
      steps.confirmed = Fixture.state();
      source("the docs").click(); await tick();
      steps.direct = Fixture.state();
      return steps;
    })()`);
  });
  assert.deepEqual(seen.asked, { opened: [], question: "Open other.example?", body: "The link text shows https://docs.example, but it opens https://other.example/x." });
  assert.deepEqual(seen.cancelled, { opened: [], question: null, body: null });
  assert.deepEqual(seen.confirmed, { opened: ["https://other.example/x"], question: null, body: null });
  assert.deepEqual(seen.direct, { opened: ["https://other.example/x", "https://third.example/"], question: null, body: null });
});

test("a click on a link whose URL text names another host asks first; Cancel opens nothing, Open opens the target, other links open at once", async () => {
  const seen = await withPage(async ({ evaluate }) => {
    await evaluate(linksFixture);
    return evaluate(`(async () => {
      const tick = () => new Promise((done) => setTimeout(done, 0));
      const link = (text) => [...document.querySelectorAll(".markdown a")].find((anchor) => anchor.textContent === text);
      const button = (label) => [...document.querySelectorAll("dialog[open] button")].find((item) => item.textContent === label);
      Fixture.mount("[https://docs.example](https://other.example/x), [acme.dev](https://www.acme.dev/a), [the docs](https://third.example/) and [https://docs.example./x](https://fourth.example/) [https://docs.a/help](https://fifth.example/) [https://☃.example/](https://sixth.example/)");
      const steps = {};
      link("https://docs.example").click(); await tick();
      steps.asked = Fixture.state();
      button("Cancel").click(); await tick();
      steps.cancelled = Fixture.state();
      link("https://docs.example").click(); await tick();
      button("Open").click(); await tick();
      steps.confirmed = Fixture.state();
      link("acme.dev").click(); await tick();
      link("the docs").click(); await tick();
      steps.direct = Fixture.state();
      link("https://docs.example./x").click(); await tick();
      steps.dotted = Fixture.state();
      button("Cancel")?.click(); await tick();
      link("https://docs.a/help").click(); await tick();
      steps.onechar = Fixture.state();
      button("Cancel")?.click(); await tick();
      link("https://☃.example/").click(); await tick();
      steps.symbol = Fixture.state();
      button("Cancel")?.click(); await tick();
      return steps;
    })()`);
  });
  assert.deepEqual(seen.asked, { opened: [], question: "Open other.example?", body: "The link text shows https://docs.example, but it opens https://other.example/x." });
  assert.deepEqual(seen.cancelled, { opened: [], question: null, body: null });
  assert.deepEqual(seen.confirmed, { opened: ["https://other.example/x"], question: null, body: null });
  assert.deepEqual(seen.direct, { opened: ["https://other.example/x", "https://www.acme.dev/a", "https://third.example/"], question: null, body: null });
  assert.deepEqual(seen.dotted, { opened: ["https://other.example/x", "https://www.acme.dev/a", "https://third.example/"], question: "Open fourth.example?",
    body: "The link text shows https://docs.example./x, but it opens https://fourth.example/." });
  assert.deepEqual(seen.onechar, { opened: ["https://other.example/x", "https://www.acme.dev/a", "https://third.example/"], question: "Open fifth.example?",
    body: "The link text shows https://docs.a/help, but it opens https://fifth.example/." });
  assert.deepEqual(seen.symbol, { opened: ["https://other.example/x", "https://www.acme.dev/a", "https://third.example/"], question: "Open sixth.example?",
    body: "The link text shows https://☃.example/, but it opens https://sixth.example/." });
});
