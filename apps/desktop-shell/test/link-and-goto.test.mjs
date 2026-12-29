import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const { matchTargets, ROWS_MAX, QUERY_MAX } = await import(new URL("goto.js", FRONTEND).href);
const { safeHref, urlParses, URL_CHARS_MAX } = await import(new URL("url.js", FRONTEND).href);

const labels = (targets, query) => matchTargets(targets.map((label) => ({ label })), query).map(({ label }) => label);

test("a prefix comes before a text that holds the query, and that before letters in order", () => {
  const all = ["x-ab-d", "a.b.c", "abc", "zabc", "ABC two", "acb", "nothing"];
  assert.deepEqual(labels(all, "  AbC "), ["abc", "ABC two", "zabc", "a.b.c"]);
  assert.deepEqual(labels(all, "a b c"), ["a.b.c", "abc", "zabc", "ABC two"]);
  assert.deepEqual(labels(all, "   "), all);
  assert.deepEqual(labels(["ab", "a"], "aa"), []);
  const many = Array.from({ length: ROWS_MAX + 3 }, (_, at) => `row ${at}`);
  assert.deepEqual(labels(["a row", ...many], "row"), many.slice(0, ROWS_MAX));
  const long = "a".repeat(QUERY_MAX);
  assert.deepEqual(labels([long], `${long}b`), [long]);
});

test("a link is offered only as an absolute web address without blanks", () => {
  for (const good of ["http://a", "HTTPS://a.test/x?y#z", "https://u@a.test", `https://a/${"p".repeat(URL_CHARS_MAX - 10)}`]) {
    assert.equal(safeHref(good), good);
  }
  for (const bad of [null, undefined, "", "a.test", "//a.test", "ftp://a", "javascript:alert(1)", "https:a", "https:///a",
    "https:\\\\a", "https://a b", "https://a\u0001", "https://a\u0085", "https://[", `https://a/${"p".repeat(URL_CHARS_MAX - 9)}`]) {
    assert.equal(safeHref(bad), null, JSON.stringify(bad));
  }
});

test("whether a URL parses is the same with and without URL.canParse", () => {
  for (const native of [true, false]) {
    assert.equal(urlParses("https://a.test", native), true);
    assert.equal(urlParses("mailto:a@b", native), true);
    assert.equal(urlParses("https://[", native), false);
    assert.equal(urlParses("a.test", native), false);
  }
  assert.equal(urlParses("x:y"), true);
});
