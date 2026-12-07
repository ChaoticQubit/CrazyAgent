import assert from "node:assert/strict";
import test from "node:test";
import "./load-source.mjs";

const md = await import("../src/render/markdown.tsx");
const inline = await import("../src/render/inline.ts");

const cpuMs = (run) => {
  const started = process.cpuUsage();
  const result = run();
  const used = process.cpuUsage(started);
  return { result, ms: (used.user + used.system) / 1000 };
};

const TIMED_PARSES = 3;
const ANGLE_RATIO_MAX = 5;
const BARE_URL_RATIO_MAX = 3.5;

/** Times a source's parse so that the warm-up and one slow parse do not count.
 * Input: the Markdown. Output: how many blocks it parses to, and the least CPU ms of
 * TIMED_PARSES parses, the first of them the warm-up. */
const leastMs = (source) => {
  const runs = Array.from({ length: TIMED_PARSES }, () => cpuMs(() => md.parseMarkdown(source).length));
  return { blocks: runs[0].result, ms: Math.min(...runs.map(({ ms }) => ms)) };
};

/** Holds each shape's parse under a multiple of its baseline's: a text of the same size that never
 * runs the code the row guards, so the machine's speed drops out. Inputs: the test context, the
 * shapes' names, the shapes, one baseline for each shape or one for them all, and the multiple. */
const assertNearBaseline = (t, names, shapes, baselines, bound) => {
  let base = NaN;
  const runs = shapes.map((source, at) => {
    const { blocks, ms } = leastMs(source);
    if (at < baselines.length) base = leastMs(baselines[at]).ms;
    return { blocks, ms, base, ratio: ms / base };
  });
  const took = runs.map(({ ms, base, ratio }) => `${Math.round(ms)}/${Math.round(base)}=${ratio.toFixed(2)}`);
  const message = `${names} took ${took.join(", ")} (shape ms/baseline ms=ratio), bound ${bound}`;
  t.diagnostic(message);
  assert.ok(runs.every(({ ratio }) => ratio < bound), message);
  assert.ok(runs.every(({ blocks }) => blocks === 1));
};

test("an autolink holds no <, so only the last < before a > can open one", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("<<https://a.dev/>"), [text("<"), link("https://a.dev/")]);
  assert.deepEqual(md.parseInline("a <b <https://c.dev/> d"), [text("a <b "), link("https://c.dev/"), text(" d")]);
  assert.deepEqual(md.parseInline("<https://a.dev/<b>"), [text("<"), link("https://a.dev/"), text("<b>")]);
  assert.deepEqual(md.parseInline("<https://a.dev/x<y>z>"), [text("<"), link("https://a.dev/x"), text("<y>z>")]);
});

test("a full-size paragraph of < runs parses in linear time", (t) => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const shapes = [fill("<".repeat(2047) + ">"), fill("<https://".repeat(227) + ">"), "<".repeat(size - 1) + ">"];
  assertNearBaseline(t, "< runs, <https:// runs and one long < run", shapes, shapes.map((source) => source.replaceAll("<", "\"")), ANGLE_RATIO_MAX);
  const { result, ms } = cpuMs(() => md.parseMarkdown(fill("<https://a.dev/")));
  assert.ok(ms < 1500 && result.length === 1, `<https://a.dev/ runs with no > took ${Math.round(ms)} ms`);
});

const PARSE_CASES = ["http://a.dev", "https://a.dev:9", "http://a:99999", "http://", "http://[", "http://a)http:", "https://a@b:9", "http://\\a", "a.dev"];
const parses = (url) => {
  try {
    return new URL(url) instanceof URL;
  } catch {
    return false;
  }
};

test("urlParses answers as new URL does through URL.canParse", () => {
  assert.equal(typeof URL.canParse, "function");
  for (const url of PARSE_CASES) assert.equal(inline.urlParses(url), parses(url), url);
});

test("urlParses answers as new URL does through its fallback", () => {
  for (const url of PARSE_CASES) assert.equal(inline.urlParses(url, false), parses(url), url);
});

test("a refused bare URL start leaves every later start in its run to be read", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("http://\u0080http://a.dev"), [text("http://\u0080"), link("http://a.dev")]);
  assert.deepEqual(md.parseInline("http://a:99999/http://a.dev"), [text("http://a:99999/"), link("http://a.dev")]);
  assert.deepEqual(md.parseInline("http://a:99999/http://a.dev..."), [text("http://a:99999/"), link("http://a.dev"), text("...")]);
});

test("a full-size paragraph of refused bare URL starts parses in linear time", (t) => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const shapes = [["http://a\u0080", 226, ""], ["http://a/", 226, "\u0080"], ["http://a:99999/", 135, ""],
    ["http://a:99999/", 68, ".".repeat(1000)], ["http://a)", 226, ""], ["http://[", 254, ""], ["http:///", 256, ""]];
  const sources = shapes.map(([unit, count, tail]) => fill(unit.repeat(count) + tail + " "));
  assertNearBaseline(t, "control mid, control at end, refused port, refused port with dots, ) runs, [ runs and empty hosts", sources, [("[" + sources[0]).slice(0, size)], BARE_URL_RATIO_MAX);
});

test("a bare URL reads the whole character before it: a letter outside the BMP keeps it text, a symbol does not", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("Ahttps://example.test/"), [text("Ahttps://example.test/")]);
  assert.deepEqual(md.parseInline("\u{1F642}https://example.test/"), [text("\u{1F642}"), link("https://example.test/")]);
  assert.deepEqual(md.parseInline("\u{10400}https://example.test/"), [text("\u{10400}https://example.test/")]);
  assert.deepEqual(md.parseInline("x \u{10400}https://example.test/"), [text("x \u{10400}https://example.test/")]);
});

test("an autolink or bare URL past the emphasis depth cap is drawn as its source, as a label link is", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  const nest = (inner) => em(text("a "), em(text("b "), em(text("c "), em(text(`d ${inner} d`)), text(" c")), text(" b")), text(" a"));
  assert.deepEqual(md.parseInline("*b *c *d <https://x.dev/> d* c* b*"), [em(text("b "), em(text("c "), em(text("d "), link("https://x.dev/"), text(" d")), text(" c")), text(" b"))]);
  assert.deepEqual(md.parseInline("*a *b *c *d [x](https://x.dev/) d* c* b* a*"), [nest("[x](https://x.dev/)")]);
  assert.deepEqual(md.parseInline("*a *b *c *d <https://x.dev/> d* c* b* a*"), [nest("<https://x.dev/>")]);
  assert.deepEqual(md.parseInline("*a *b *c *d https://x.dev/ d* c* b* a*"), [nest("https://x.dev/")]);
});

test("a pointy link destination reads to its > before a parenthesis inside it can close the link", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href, label) => ({ kind: "link", href, children: [text(label)] });
  assert.deepEqual(md.parseInline("[Docs](<https://docs.example/a>)"), [link("https://docs.example/a", "Docs")]);
  assert.deepEqual(md.parseInline("[Docs](<https://docs.example/a)b>)"), [link("https://docs.example/a)b", "Docs")]);
  assert.deepEqual(md.parseInline("[d](<https://e.com/a)b>) after"), [link("https://e.com/a)b", "d"), text(" after")]);
  assert.deepEqual(md.parseInline("[d](<https://e.com/a> \"t\") after"), [link("https://e.com/a", "d"), text(" after")]);
  assert.deepEqual(md.parseInline("[d](<https://e.com/a> (t) ) after"), [link("https://e.com/a", "d"), text(" after")]);
  assert.deepEqual(md.parseInline("[](<)>>)"), [text("[](<)>>)")]);
  assert.deepEqual(md.parseInline("[](<(>>)"), [text("[](<(>>)")]);
  assert.deepEqual(md.parseInline("[](<)> x)"), [text("[](<)> x)")]);
  assert.deepEqual(md.parseInline("[](<)> \"x >)"), [text("[](<)> \"x >)")]);
  assert.deepEqual(md.parseInline("[d](<https://e.com/a>b) after"), [text("[d]("), link("https://e.com/a", "https://e.com/a"), text("b) after")]);
});

test("a full-size paragraph of pointy destinations with open titles parses in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const runs = ["[](<a> \"", "[](<a> '", "[](<a> (", "[](<a> \"x", "[](<a> x"].map((unit) => cpuMs(() => md.parseMarkdown(fill(unit))));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `pointy destinations with open titles took ${took.join(", ")} ms`);
  assert.ok(runs.every(({ result }) => result.length === 1));
});

test("a full-size paragraph of pointy destination openers parses in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const runs = [fill("[a](<"), fill("[a](<\\<"), "[a](<" + "\\<".repeat((size - 8) / 2) + ">)"].map((source) => cpuMs(() => md.parseMarkdown(source)));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `pointy opener runs, escaped < runs and one long pointy destination took ${took.join(", ")} ms`);
  assert.ok(runs.every(({ result }) => result.length === 1));
});

test("a plain link destination closes its link only through an optional title to ), as cmark-gfm reads it", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href, label) => ({ kind: "link", href, children: [text(label)] });
  const url = "https://example.com/";
  const deep = "[a](x" + "(".repeat(33) + ")".repeat(33) + ")";
  assert.deepEqual(md.parseInline("[docs](https://example.com/ (a\\)b))"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/(x) \"t\")"), [link("https://example.com/(x)", "docs")]);
  assert.deepEqual(md.parseInline("[docs]( https://example.com/ )"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[docs]( <https://example.com/> )"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[a](x" + "(".repeat(32) + ")".repeat(32) + ")"), [text("a")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/ \"a\\\")"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/ \"see (notes\")"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/ 'a)b')"), [link(url, "docs")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/ x)"), [text("[docs]("), link(url, url), text(" x)")]);
  assert.deepEqual(md.parseInline("[docs](https://example.com/ \"open)"), [text("[docs]("), link(url, url), text(" \"open)")]);
  assert.deepEqual(md.parseInline("[docs]( <https://e.com/a)b> )"), [link("https://e.com/a)b", "docs")]);
  assert.deepEqual(md.parseInline(deep), [text(deep)]);
  assert.deepEqual(md.parseInline("x](<a> \"[c](https://c.dev/)\")"), [text("x](<a> \""), link("https://c.dev/", "c"), text("\")")]);
  assert.deepEqual(md.parseInline("[d](<https://e.com/a> \"t\\\") after"), [link("https://e.com/a", "d"), text(" after")]);
});

test("a link's parts may each sit after one line ending, and spacechars sit between them, as cmark-gfm reads an inline link", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href, label) => ({ kind: "link", href, children: [text(label)] });
  const url = "https://e.dev/";
  const bare = (rest) => [text("[x]("), link(url, url), text(rest)];
  assert.deepEqual(md.parseInline("[x](https://e.dev/\n\"t\")"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/\n)"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](\nhttps://e.dev/)"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/ \"t\nu\"\n)"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](<https://e.dev/>\n(t))"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/(\n)"), [link("https://e.dev/(", "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/ \v\"t\"\f)"), [link(url, "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/\n\n)"), bare("\n\n)"));
  assert.deepEqual(md.parseInline("[x](https://e.dev/\n \n\"t\")"), bare("\n \n\"t\")"));
  assert.deepEqual(md.parseInline("[x](https://e.dev/ \"t\n\nu\")"), bare(" \"t\n\nu\")"));
});

test("a plain link destination ends only at a space, a tab or a line ending, as cmark-gfm's does, so safeHref sees the rest", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href, label) => ({ kind: "link", href, children: [text(label)] });
  assert.deepEqual(md.parseInline("[x](https://e.dev/a\u00a0b)"), [link("https://e.dev/a\u00a0b", "x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/a\u2028b \"t\")"), [link("https://e.dev/a\u2028b", "x")]);
  assert.deepEqual(md.parseInline("[x](\u00a0https://e.dev/)"), [text("x")]);
  assert.deepEqual(md.parseInline("[x](https://e.dev/\vb)"), [text("x")]);
  assert.deepEqual(md.parseInline("[x](<https://e.dev/a\u00a0b>)"), [link("https://e.dev/a\u00a0b", "x")]);
});

test("a full-size paragraph of links split across lines parses in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const runs = ["[](a\n\"", "[](a\n'", "[](a\n(", "[](a \"x\n", "[](a\n", "[](\n", "[](<a>\n\""].map((unit) => cpuMs(() => md.parseMarkdown(fill(unit))));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `links split across lines took ${took.join(", ")} ms`);
  assert.ok(runs.every(({ result }) => result.length === 1));
});

test("a full-size paragraph of plain destinations with open titles or deep parentheses parses in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const runs = ["[](a \"", "[](a '", "[](a (", "[](a \"x", "[](a x", "[](a(", "[]( a", "[](a[](<b> \""].map((unit) => cpuMs(() => md.parseMarkdown(fill(unit))));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `plain destinations with open titles or deep parentheses took ${took.join(", ")} ms`);
  assert.ok(runs.every(({ result }) => result.length === 1));
});

test("a link voids the labels around it even when its own target is refused, as cmark-gfm voids them", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("[see [details](ref) here](https://docs.example/)"), [text("[see details here]("), link("https://docs.example/"), text(")")]);
});

test("link text with a user name before @ asks when the user name or the host after the last @ differs from the target", () => {
  assert.equal(md.linkTargetHost("https://github.com@evil.example", "https://evil.example/"), "evil.example");
  assert.equal(md.linkTargetHost("https://docs.example@intranet/", "https://intranet/"), "intranet");
  assert.equal(md.linkTargetHost("https://user@acme.dev/", "https://acme.dev/"), "acme.dev");
  assert.equal(md.linkTargetHost("https://docs.example@intranet/", "https://docs.example/"), "docs.example");
});

test("link text whose URL host equals the target's does not ask, whatever symbols, dots or copies it holds", () => {
  const many = (count) => Array.from({ length: count }, () => "https://acme.dev").join(" ");
  assert.equal(md.linkTargetHost(many(md.SHOWN_HOSTS_MAX + 1), "https://acme.dev/"), "acme.dev");
  assert.equal(md.linkTargetHost("https://a\u2603.example/", "https://a\u2603.example/"), null);
  assert.equal(md.linkTargetHost("https://docs.example-/", "https://docs.example-/"), null);
  assert.equal(md.linkTargetHost("https://docs.example../x", "https://docs.example../x"), null);
  assert.equal(md.linkTargetHost(many(md.SHOWN_HOSTS_MAX / 2 + 1), "https://acme.dev/"), null);
});

test("link text with a special scheme names the host after any run of slashes or backslashes, as the URL parser reads it", () => {
  const target = "https://good.example/";
  for (const form of ["https:///", "https:////", "https:\\\\", "https:/\\", "https:/", "https:", "HTTPS:///", "http:///", "ws:///", "wss:\\\\", "ftp:/"]) {
    assert.equal(new URL(`${form}evil.example`).hostname, "evil.example", form);
    assert.equal(md.linkTargetHost(`${form}evil.example`, target), "good.example", form);
    assert.equal(md.linkTargetHost(`${form}good.example`, target), null, form);
  }
  assert.equal(md.linkTargetHost("https:\\\\evil", target), "good.example");
  assert.equal(md.linkTargetHost("https:///good.example@evil.example", target), "good.example");
  assert.equal(md.linkTargetHost("xhttps:///evil.example", target), "good.example");
  assert.equal(new URL("file:\\\\evil").hostname, "evil");
  assert.equal(md.linkTargetHost("file:\\\\evil", target), "good.example");
  assert.equal(md.linkTargetHost("file:///evil.example", target), null);
  assert.equal(new URL("foo:///evil.example").hostname, "");
  assert.equal(md.linkTargetHost("foo:///evil.example", target), null);
});

test("host-shaped pieces in a shown URL's path, query or fragment are not hosts the text names, and hosts outside it still are", () => {
  const target = "https://good.example/";
  for (const text of ["https://good.example/x,evil.example", "https://good.example/@evil.example", "https://good.example\\evil.example",
    "https://good.example/?u=x,evil.example", "https://good.example/#x,evil.example", "https:///good.example/x,evil.example"]) {
    assert.equal(new URL(text).hostname, "good.example", text);
    assert.equal(md.linkTargetHost(text, target), null, text);
  }
  assert.equal(md.linkTargetHost("https://good.example/x evil.example", target), "good.example");
  assert.equal(md.linkTargetHost("https://good.example/x,https://evil.example", target), "good.example");
  assert.equal(md.linkTargetHost("foo://good.example/x,evil.example", target), "good.example");
  for (const text of ["https://@/evil.example", "https://good.example@/evil.example", "https:@/evil.example", "WS:@\\evil.example"]) {
    assert.throws(() => new URL(text), TypeError, text);
    assert.equal(md.linkTargetHost(text, target), "good.example", text);
  }
});

test("link text of a full-size paragraph of @ signs and of hosts of only dots is checked in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit) => unit.repeat(Math.ceil(size / unit.length)).slice(0, size);
  const runs = ["https://" + "@".repeat(size - 8), fill("https://. "), fill("https://.@. ")].map((text) => cpuMs(() => md.linkTargetHost(text, "https://acme.dev/")));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `@ runs, empty hosts and empty user names took ${took.join(", ")} ms`);
  assert.deepEqual(runs.map(({ result }) => result), [null, "acme.dev", "acme.dev"]);
});

test("a URL in link text whose host is only a dot asks, and a dotted host glued before a scheme is a host it names", () => {
  const target = "https://good.example/";
  for (const text of ["https://./evil.example", "https://@./evil.example", "evil.examplehttps://good.example", "evil.examplehttps:///good.example/x"]) {
    assert.equal(md.linkTargetHost(text, target), "good.example", text);
  }
  assert.equal(md.linkTargetHost("xhttps://good.example/x,evil.example", target), null);
});

test("a special-scheme URL in link text whose authority the URL parser refuses asks, whatever host its user name holds", () => {
  const target = "https://\u2603good.example/";
  for (const text of ["https:///\u2603good.example@", "https://\u2603good.example@", "https://good.example@"]) {
    assert.throws(() => new URL(text), TypeError, text);
    assert.equal(md.linkTargetHost(text, target), new URL(target).hostname, text);
  }
  assert.equal(md.linkTargetHost("https://@/x", target), null);
});

test("a dotted host glued before a scheme that is the target's own host is not asked about, and another one is", () => {
  const target = "https://good.example-/";
  assert.equal(md.linkTargetHost("good.example-https://good.example-", target), null);
  assert.equal(md.linkTargetHost("evil.example-https://good.example-", target), "good.example-");
});

test("link text of a full-size paragraph of slashes after a scheme or of host-shaped path pieces is checked in linear time", () => {
  const size = md.MARKDOWN_CHARS_MAX;
  const fill = (unit, length) => unit.repeat(Math.ceil(length / unit.length)).slice(0, length);
  const texts = ["https:" + fill("/\\", size - 18) + "good.example", "https://good.example/" + fill(",good.example", size - 21), fill("https://good.example/,x ", size)];
  const runs = texts.map((text) => cpuMs(() => md.linkTargetHost(text, "https://good.example/")));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `slash runs, path pieces and URLs with paths took ${took.join(", ")} ms`);
  assert.deepEqual(runs.map(({ result }) => result), [null, null, "good.example"]);
});

test("link text with a long run of dots in a host is checked in linear time", () => {
  const dots = ".".repeat(100_000);
  const runs = ["https://a" + dots + "b", "https://" + dots].map((text) => cpuMs(() => md.linkTargetHost(text, "https://acme.dev/")));
  const took = runs.map(({ ms }) => Math.round(ms));
  assert.ok(took.every((ms) => ms < 1500), `dot runs took ${took.join(", ")} ms`);
});
