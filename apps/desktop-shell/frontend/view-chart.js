import { SVG_NS } from "./icons.js";
import { h } from "./view-inputs.js";

const WIDTH = 600;
const HEIGHT = 220;
const FLOOR = HEIGHT - 20;
const TOP = 8;
const LABELS_MAX = 8;
const BAR_MAX = 28;
const PARTS = ["s0", "s1", "s2"];
const NAME_CHARS_MAX = 10;

const svg = (tag, key, cls, attrs, extra = {}) => h(tag, key, cls, { ns: SVG_NS, attrs, ...extra });
const tenth = (value) => Math.round(value * 10) / 10;

/** The bar's numbers as one line: its label, then each series with its text. */
function words(series, bar) {
  const parts = series.map((name, at) => `${name} ${bar.texts[at]}`);
  return `${bar.label}: ${parts.join(", ")}`;
}

function column(chart, bar, at, slot, top) {
  const width = Math.min(BAR_MAX, slot * 0.7);
  const x = tenth(at * slot + (slot - width) / 2);
  const every = Math.ceil(chart.bars.length / LABELS_MAX);
  let base = 0;
  const rects = chart.series.map((name, part) => {
    const from = base;
    base += bar.values[part];
    const y = tenth(FLOOR - (base / top) * (FLOOR - TOP));
    const height = tenth(((base - from) / top) * (FLOOR - TOP));
    return svg("rect", `r${part}`, PARTS[part], {
      x: String(x), y: String(y), width: String(tenth(width)), height: String(height), rx: "2",
    }, { kids: [svg("title", "t", "", {}, { text: `${bar.label}: ${bar.texts[part]} ${name}` })] });
  });
  const label = at % every === 0
    ? [svg("text", "x", "ax", { x: String(tenth(x + width / 2)), y: String(HEIGHT - 6), "text-anchor": "middle" }, { text: bar.label })]
    : [];
  return svg("g", `b${at}`, "", {}, { kids: [...rects, ...label] });
}

/** The bars as rows, for names too long to stand under a column: the name, a bar as long as its
 * share of the longest, and its numbers. Inputs: the checked component and each bar's sum.
 * Output: the view node. */
function rows({ series, bars }, sums) {
  const top = Math.max(1, ...sums);
  const numbers = (bar) => (series.length === 1 ? bar.texts[0] : series.map((name, at) => `${name} ${bar.texts[at]}`).join(", "));
  return h("ul", "rows", "chart-rows", {
    kids: bars.map((bar, at) => h("li", `b${at}`, "chart-row", {
      kids: [
        h("span", "name", "chart-name", { text: bar.label }),
        h("span", "track", "chart-track", {
          attrs: { "aria-hidden": "true" },
          kids: series.map((_, part) => h("i", `i${part}`, PARTS[part], { style: { width: `${tenth((bar.values[part] / top) * 100)}%` } })),
        }),
        h("span", "numbers", "chart-numbers", { text: numbers(bar) }),
      ],
    })),
  });
}

/** A chart of stacked bars, with a legend when it has more than one series. Columns carry every
 * bar's numbers in their accessible name; bars with a long name are drawn as rows. Inputs: the node key and the checked component. Output:
 * the view node. */
export function chart(key, component) {
  const { title, series, bars } = component;
  const sums = bars.map((bar) => bar.values.reduce((sum, value) => sum + value, 0));
  const legend = series.length < 2 ? [] : [h("div", "legend", "chart-legend", {
    kids: series.map((name, at) => h("span", `l${at}`, "", {
      kids: [h("i", "i", PARTS[at]), h("span", "n", "", { text: name })],
    })),
  })];
  const caption = h("figcaption", "title", "", { text: title });
  if (bars.some((bar) => bar.label.length > NAME_CHARS_MAX)) {
    return h("figure", key, "chart", { kids: [caption, ...legend, rows(component, sums)] });
  }
  const top = Math.max(1, ...sums) * 1.1;
  const slot = WIDTH / Math.max(1, bars.length);
  const drawing = svg("svg", "plot", "chart-plot", {
    viewBox: `0 0 ${WIDTH} ${HEIGHT}`, role: "img",
    "aria-label": [title, ...bars.map((bar) => words(series, bar))].join(". "),
  }, {
    kids: [
      svg("line", "floor", "gl", { x1: "0", x2: String(WIDTH), y1: String(FLOOR), y2: String(FLOOR) }),
      ...bars.map((bar, at) => column(component, bar, at, slot, top)),
    ],
  });
  return h("figure", key, "chart", { kids: [caption, ...legend, drawing] });
}
