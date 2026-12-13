import assert from "node:assert/strict";
import test from "node:test";
import "./load-source.mjs";

const md = await import("../src/render/markdown.tsx");

const cpuMs = (run) => {
  const started = process.cpuUsage();
  const result = run();
  const used = process.cpuUsage(started);
  return { result, ms: (used.user + used.system) / 1000 };
};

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

test("no inline line of markers, brackets and a link throws, at the top or past the depth cap", () => {
  const units = ["*", "_", "[", "]", "(", ")", "<", ">", "a", " ", "[a](<https://e.dev/)"];
  let lines = [""];
  let count = 0;
  const { ms } = cpuMs(() => {
    for (let length = 1; length <= 4; length += 1) {
      lines = lines.flatMap((line) => units.map((unit) => line + unit));
      for (const line of lines) {
        try {
          md.parseInline(line);
          md.parseInline(line, 3);
        } catch (error) {
          assert.fail(`${JSON.stringify(line)}: ${error.message}`);
        }
        count += 1;
      }
    }
  });
  assert.equal(count, 16104);
  assert.ok(ms < 1000, `took ${Math.round(ms)} ms`);
});

test("a marker inside a paired link label never pairs with emphasis outside it", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const strong = (...children) => ({ kind: "strong", children });
  const link = (...children) => ({ kind: "link", href: "https://docs.example/", children });
  assert.deepEqual(md.parseInline("*Read [a*b](https://docs.example/) now*"), [em(text("Read "), link(text("a*b")), text(" now"))]);
  assert.deepEqual(md.parseInline("**Read [a**b](https://docs.example/) now**"), [strong(text("Read "), link(text("a**b")), text(" now"))]);
  assert.deepEqual(md.parseInline("_x [a_b](https://docs.example/) y_"), [em(text("x "), link(text("a_b")), text(" y"))]);
  assert.deepEqual(md.parseInline("*a [b *c* d](https://docs.example/) e*"), [em(text("a "), link(text("b "), em(text("c")), text(" d")), text(" e"))]);
  assert.deepEqual(md.parseInline("*Read [a*b now*"), [em(text("Read [a")), text("b now*")]);
  assert.deepEqual(md.parseInline("*Read [a*b](no-href) now*"), [em(text("Read a*b now"))]);
  assert.deepEqual(md.parseInline("*a [b*](https://docs.example/)*"), [em(text("a "), link(text("b*")))]);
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

test("no bare URL binds inside a link label, so a * in its path stays a marker there", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const link = (href, ...children) => ({ kind: "link", href, children });
  assert.deepEqual(md.parseInline("*see https://a.dev/x*y here*"), [em(text("see "), link("https://a.dev/x*y", text("https://a.dev/x*y")), text(" here"))]);
  assert.deepEqual(md.parseInline("[*see https://a.dev/x*y here*"), [text("["), em(text("see https://a.dev/x")), text("y here*")]);
  assert.deepEqual(md.parseInline("[*see https://a.dev/x*y here*](https://b.dev/)"), [link("https://b.dev/", em(text("see https://a.dev/x")), text("y here*"))]);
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

test("a label's edge runs read the [ and ] around it, as cmark-gfm reads the source, so the rule of 3 holds there", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const link = (...children) => ({ kind: "link", href: "https://e.dev/", children });
  assert.deepEqual(md.parseInline("[*.a**](https://e.dev/)"), [link(text("*.a**"))]);
  assert.deepEqual(md.parseInline("[*a.**](https://e.dev/)"), [link(text("*a.**"))]);
  assert.deepEqual(md.parseInline("[_.a__](https://e.dev/)"), [link(text("_.a__"))]);
  assert.deepEqual(md.parseInline("[*a**](https://e.dev/)"), [link(em(text("a")), text("*"))]);
});
