import assert from "node:assert/strict";
import test from "node:test";
import * as inline from "../frontend/inline.js";
import * as md from "../frontend/markdown.js";

const PARSE_CASES = ["http://a.dev", "https://a.dev:9", "http://a:99999", "http://", "http://[", "http://a)http:", "https://a@b:9", "http://\\a", "a.dev"];
const parses = (url) => {
  try {
    return new URL(url) instanceof URL;
  } catch {
    return false;
  }
};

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

test("an autolink holds no <, so only the last < before a > can open one", () => {
  const text = (value) => ({ kind: "text", text: value });
  const link = (href) => ({ kind: "link", href, children: [text(href)] });
  assert.deepEqual(md.parseInline("<<https://a.dev/>"), [text("<"), link("https://a.dev/")]);
  assert.deepEqual(md.parseInline("a <b <https://c.dev/> d"), [text("a <b "), link("https://c.dev/"), text(" d")]);
  assert.deepEqual(md.parseInline("<https://a.dev/<b>"), [text("<"), link("https://a.dev/"), text("<b>")]);
  assert.deepEqual(md.parseInline("<https://a.dev/x<y>z>"), [text("<"), link("https://a.dev/x"), text("<y>z>")]);
});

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

test("no bare URL binds inside a link label, so a * in its path stays a marker there", () => {
  const text = (value) => ({ kind: "text", text: value });
  const em = (...children) => ({ kind: "em", children });
  const link = (href, ...children) => ({ kind: "link", href, children });
  assert.deepEqual(md.parseInline("*see https://a.dev/x*y here*"), [em(text("see "), link("https://a.dev/x*y", text("https://a.dev/x*y")), text(" here"))]);
  assert.deepEqual(md.parseInline("[*see https://a.dev/x*y here*"), [text("["), em(text("see https://a.dev/x")), text("y here*")]);
  assert.deepEqual(md.parseInline("[*see https://a.dev/x*y here*](https://b.dev/)"), [link("https://b.dev/", em(text("see https://a.dev/x")), text("y here*"))]);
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


test("only http and https links become links, and the Sources list holds each once", () => {
  const source = "See [Acme](https://acme.dev) and https://beta.dev/x.\n\n- [Acme again](https://acme.dev)\n- [bad](javascript:x)";
  assert.deepEqual(md.markdownLinks(md.parseMarkdown(source)), [
    { href: "https://acme.dev", text: "Acme" },
    { href: "https://beta.dev/x", text: "https://beta.dev/x" },
  ]);
});

test("no inline line of markers, brackets and a link throws, at the top or past the depth cap", () => {
  const units = ["*", "_", "[", "]", "(", ")", "<", ">", "a", " ", "[a](<https://e.dev/)"];
  let lines = [""];
  let count = 0;
  for (let length = 1; length <= 4; length += 1) {
    lines = lines.flatMap((line) => units.map((unit) => line + unit));
    for (const line of lines) {
      md.parseInline(line);
      md.parseInline(line, 3);
      count += 1;
    }
  }
  assert.equal(count, 16104);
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
});
