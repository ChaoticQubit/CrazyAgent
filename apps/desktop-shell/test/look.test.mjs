import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const css = readFileSync(new URL("../frontend/page.css", import.meta.url), "utf8");

const tokens = (block) => Object.fromEntries([...block.matchAll(/--([a-z0-9-]+):\s*(#[0-9a-f]{6});/gu)]
  .map(([, name, value]) => [name, value]));
const body = (from) => css.slice(css.indexOf("{", css.indexOf(from)) + 1, css.indexOf("}", css.indexOf(from)));
const light = tokens(body(":root {"));
const themes = {
  light,
  dark: { ...light, ...tokens(body(':root[data-theme="dark"]')) },
  system: { ...light, ...tokens(body(':root:not([data-theme="light"])')) },
};

const luminance = (hex) => [1, 3, 5]
  .map((at) => parseInt(hex.slice(at, at + 2), 16) / 255)
  .map((part) => (part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4))
  .reduce((sum, part, at) => sum + part * [0.2126, 0.7152, 0.0722][at], 0);
const ratio = (one, other) => {
  const [high, low] = [luminance(one), luminance(other)].sort((left, right) => right - left);
  return (high + 0.05) / (low + 0.05);
};

const SURFACES = ["bg", "surface", "surface-2"];
const TEXT = [
  ...["text", "text-2", "text-3"].flatMap((ink) => SURFACES.map((under) => [ink, under])),
  ["text", "surface-3"], ["text-2", "surface-3"], ["on-primary", "primary"], ["on-primary", "primary-hover"],
  ["on-danger", "danger-solid"], ["text-2", "accent-soft"],
  ["accent-text", "bg"], ["accent-text", "surface"], ["accent-text", "accent-soft"],
  ...["ok", "warn", "danger", "running"].flatMap((tone) => [[tone, "bg"], [tone, "surface"], [tone, `${tone}-soft`]]),
];
const EDGES = SURFACES.slice(0, 2).flatMap((under) => [["border-input", under], ["focus", under]]);

for (const [name, theme] of Object.entries(themes)) {
  test(`${name}: text is at 4.5:1 and control edges and focus at 3:1`, () => {
    for (const [pairs, least] of [[TEXT, 4.5], [EDGES, 3]]) {
      for (const [ink, under] of pairs) {
        const got = ratio(theme[ink], theme[under]);
        assert.ok(got >= least, `${ink} on ${under} is ${got.toFixed(2)}, under ${least}`);
      }
    }
  });
}

const PAPER = { bg: "#f2eee6", primary: "#c23a20", focus: "#e5482d", "terminal-cursor": "#ff6a45" };
const INK = { bg: "#161513", primary: "#ff6a45", focus: "#ff8a6b", "terminal-cursor": "#ff6a45" };

test("the colours are 2.4.4's paper and vermilion in light, dark and system", () => {
  for (const [name, expected] of [["light", PAPER], ["dark", INK], ["system", INK]]) {
    for (const [token, value] of Object.entries(expected)) assert.equal(themes[name][token], value, `${name} --${token}`);
  }
});

test("every motion either takes its time from a duration token or waits for no preference", () => {
  const reduced = body("@media (prefers-reduced-motion: reduce)");
  assert.match(css, /--dur-fast: 0ms;\s*--dur-base: 0ms;/u, reduced);
  for (const line of css.split("\n")) {
    if (line.includes("prefers-reduced-motion: no-preference")) continue;
    assert.doesNotMatch(line, /[;{]\s*animation:/u, line);
    for (const [, value] of line.matchAll(/[;{]\s*transition:([^;}]+)/gu)) {
      for (const part of value.split(/,(?![^(]*\))/u)) assert.match(part, /var\(--dur-(fast|base)\)/u, line);
    }
  }
});

test("a button in a column, a card or a dialog keeps its own width, and forms stay readable", () => {
  assert.match(css, /\.ui-column > \.btn, \.frame-view > \.btn \{ align-self: flex-start; \}/u);
  assert.match(css, /\.ui-row > \.badge \{ align-self: center; \}/u, "a state word in a row of buttons sits on their middle line");
  assert.match(css, /\.ui-meter \{ display: grid; grid-template-columns: max-content minmax\(0, 1fr\);/u, "the name of a limit keeps its line and its words wrap");
  assert.match(css, /\.ui-card > \.btn,[^{]*\.dialog-body > \.btn \{ justify-self: start; \}/u);
  assert.match(css, /\.ui-form \{[^}]*max-width: 560px;/u);
  assert.match(css, /\.frame-main :is\([^{]*\.ui-text,[^{]*\{ max-width: 760px; \}/u);
  assert.doesNotMatch(css, /\.frame-main > \* \{[^}]*max-width/u, "tables, charts and diffs keep the page width");
});

test("hidden words stay inside the scrolling page, so they cannot make the window itself scroll", () => {
  assert.match(css, /\.visually-hidden \{[^}]*position: absolute/u);
  assert.match(css, /\.frame-main \{[^}]*position: relative/u, "the page holds what is placed inside it");
});

test("the tab bar and a narrow window's settings areas wrap instead of cutting them off", () => {
  const narrow = css.slice(css.indexOf("@media (max-width: 760px)"), css.indexOf(".settings-theme, .settings-later"));
  assert.match(css, /\.frame-tabs \{[^}]*flex-wrap: wrap;/u, "the tabs wrap at every width");
  assert.match(narrow, /\.settings-nav \{[^}]*flex-wrap: wrap;/u);
  assert.match(narrow, /\.settings-nav > div \{[^}]*flex-wrap: wrap;/u);
});

test("a long project name is cut with an ellipsis instead of widening the sidebar", () => {
  assert.match(css, /\.frame-nav-pages \.ui-list \{[^}]*grid-template-columns: minmax\(0, 1fr\);/u);
});

test("buttons weigh as in 2.4.4, and menus, segmented choices and filled splits are styled", () => {
  assert.match(css, /\.btn \{[^}]*border: 1px solid var\(--border-input\);/u);
  assert.match(css, /\.btn\.quiet \{[^}]*border-color: transparent;[^}]*color: var\(--accent-text\);/u);
  assert.match(css, /\.btn\.danger \{[^}]*background: var\(--danger-solid\);[^}]*color: var\(--on-danger\);/u);
  assert.match(css, /\.btn\.icon-only \{[^}]*width: 28px; height: 28px;/u);
  assert.match(css, /\.menu-list \{[^}]*position: absolute;[^}]*z-index: var\(--z-menu\);/u);
  assert.match(css, /\.segmented button\[aria-checked="true"\] \{ background: var\(--accent-soft\); color: var\(--accent-text\);/u);
  assert.match(rule(".segmented-field"), /display: grid;[^}]*justify-items: start; min-width: 0;/u);
  assert.match(css, /@media \(max-width: 1100px\) \{[^@]*\.ui-split\.ui-fill[^@]*flex-basis: auto !important;/u);
});

const rule = (selector) => new RegExp(`(?:^|\\n)${selector.replace(/[.[\]]/gu, "\\$&")} \\{([^}]*)\\}`, "u").exec(css)?.[1] ?? "";
const layer = (name) => Number(new RegExp(`--z-${name}:\\s*(\\d+);`, "u").exec(css)?.[1]);

test("nothing a page draws can cover the frame's overlays or the owner's sheet", () => {
  assert.match(rule(".frame"), /isolation: isolate;/u);
  assert.match(rule(".ask-backdrop"), /z-index: var\(--z-ask\);/u);
  assert.ok(["sticky", "drawer", "dialog", "menu"].every((name) => layer(name) < layer("ask")));
  assert.match(rule(".ask-panel"), /border: 2px solid var\(--primary\);/u);
});

test("a focused page dialog wears no ring, so only the owner's sheet has a vermilion edge", () => {
  assert.match(rule(".dialog:focus, .drawer:focus"), /outline: none;/u);
});

test("a state is a filled pill in every tone, its dot kept only while it is working", () => {
  assert.match(rule(".badge"), /background: var\(--surface-2\);.*color: var\(--text-2\);/u);
  assert.match(rule(".badge"), /padding: 0 8px; border-radius: var\(--radius-control\);/u);
  for (const [tone, ink] of [["ok", "ok"], ["warn", "warn"], ["danger", "danger"], ["info", "running"]]) {
    assert.match(rule(`.badge.tone-${tone}`), new RegExp(`background: var\\(--${ink}-soft\\);`, "u"));
    assert.match(rule(`.tone-${tone}`), new RegExp(`color: var\\(--${ink}\\);`, "u"));
  }
  assert.equal(rule(".badge::before"), "");
  assert.match(rule(".badge[data-working]::before"), /background: currentColor;/u);
});

test("words and the control beside them share a middle line, and the control ends the row", () => {
  assert.match(css, /\.frame-main \.ui-row:not\(\.ui-split\) \{ align-items: center; \}/u);
  assert.match(css, /\.frame-main \.ui-row > :is\(\.ui-heading, \.ui-text, \.badge\) \+ :is\(\.btn, \.ui-menu\) \{ margin-left: auto; \}/u);
  assert.match(rule(".frame-main .ui-list-row"), /align-items: center;/u);
});

test("a list and a table are one panel whose rows are parted by lines", () => {
  for (const name of [".frame-main .ui-list", ".frame-main .ui-table"]) {
    assert.match(rule(name), /border: 1px solid var\(--border\); border-radius: var\(--radius-panel\);/u, name);
  }
  assert.match(css, /\.frame-main \.ui-list > li \+ li \{ border-top: 1px solid var\(--border\); \}/u);
  assert.match(rule(".frame-main .ui-table td"), /border-top: 1px solid var\(--border\);/u);
  assert.match(rule(".frame-main .ui-table .num"), /text-align: right;/u);
});

test("the words of a list row keep at least two fifths of it beside a wide control", () => {
  assert.match(rule(".frame-main .ui-list-row"), /grid-template-columns: minmax\(40%, 1fr\) minmax\(0, max-content\);/u);
  assert.match(rule(".frame-main .ui-list-row.ui-has-icon"), /minmax\(40%, 1fr\)/u);
});

test("a list row's choices move under its words while the Settings list still takes a column", () => {
  const under = css.split("\n").findIndex((line) => line.includes(":is(.input, .select, .segmented) { grid-column: 1 / -1;"));
  assert.match(css.split("\n")[under - 1], /^@media \(max-width: 1000px\) \{$/u);
});

test("the open row of a list is filled with the accent and keeps the fill under the pointer", () => {
  assert.match(css, /\.ui-list-row\[aria-current\], \.frame-main button\.ui-list-row\[aria-current\]:hover \{ background: var\(--accent-soft\); \}/u);
  assert.match(css, /\.ui-list-row\[aria-current\] > \.ui-text:not\(\.ui-tone-muted\) \{ color: var\(--accent-text\);/u);
});

test("a form that is one row keeps its button in that row and lets it wrap", () => {
  assert.match(css, /\.ui-form:has\(> \.ui-row:first-child:nth-last-child\(2\)\) \{ display: flex; flex-wrap: wrap; align-items: flex-end; \}/u);
});

test("a list above other content in a card keeps clear of it", () => {
  assert.match(css, /\.ui-card > :is\(\.ui-list, \.ui-table\):not\(:last-child\) \{ margin-bottom: 0;/u);
});

test("the shells and their tools share one row on Terminals, and the open shell is filled", () => {
  assert.match(css, /\[data-plugin="terminals-ui"\] \.terminal-box \{ flex-flow: row wrap;/u);
  assert.match(css, /\[data-plugin="terminals-ui"\] \.terminal-tabs \{ flex: 1 1 /u);
  assert.match(css, /\[data-plugin="terminals-ui"\] \.terminal-box > :is\(\.terminal-status, \.terminal-fix, \.terminal-screen\) \{ flex: none; width: 100%; \}/u);
  assert.match(css, /\.terminal-tabs \.btn\[aria-pressed="true"\] \{ border-color: var\(--accent-text\); background: var\(--accent-soft\); color: var\(--accent-text\); \}/u);
});

test("no rule nests :has, which a browser drops whole, and a one line row centres its words on its buttons", () => {
  for (const [selector] of css.matchAll(/[^{}]+(?=\{)/gu)) {
    for (let at = selector.indexOf(":has("); at >= 0; at = selector.indexOf(":has(", at + 1)) {
      let depth = 1;
      let end = at + 5;
      for (; depth > 0 && end < selector.length; end += 1) depth += { "(": 1, ")": -1 }[selector[end]] ?? 0;
      assert.ok(!selector.slice(at + 5, end).includes(":has("), selector.trim());
    }
  }
  assert.match(css, /\.ui-row:first-child:has\(\+ \.ui-row:last-child > \.btn:first-child\) \{ grid-row: 1 \/ span 6; align-self: center; \}/u);
});
