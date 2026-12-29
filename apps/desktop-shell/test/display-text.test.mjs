import assert from "node:assert/strict";
import test from "node:test";
import { displayText } from "../frontend/view-rich.js";

test("one selector or joiner inside an emoji stays and every other one is shown", () => {
  const cases = [
    ["\u263a\ufe0f", "\u263a\ufe0f"],
    ["\u263a\ufe0e", "\u263a\ufe0e"],
    ["a\ufe0f", "a\\ufe0f"],
    ["\ufe0f", "\\ufe0f"],
    ["\u263a\ufe0f\ufe0f", "\u263a\\ufe0f\\ufe0f"],
    ["\u263a\ufe0f\u200d\u{1f525}", "\u263a\ufe0f\u200d\u{1f525}"],
    ["\u{1f468}\ufe0e\u200d\u{1f469}", "\u{1f468}\ufe0e\\u200d\u{1f469}"],
    ["\u{1f468}\u200d", "\u{1f468}\\u200d"],
    ["\u{1f468}\u200d\u200d\u{1f469}", "\u{1f468}\\u200d\\u200d\u{1f469}"],
    ["a\ufe0f\u200d\u{1f525}", "a\\ufe0f\\u200d\u{1f525}"],
    ["a\r\n\tb\u0007\u{e0041}", "a\\u000d\n\tb\\u0007\\u{e0041}"],
  ];
  for (const [given, shown] of cases) assert.equal(displayText(given), shown);
});
