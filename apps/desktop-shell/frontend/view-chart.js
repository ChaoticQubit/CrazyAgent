import { SVG_NS } from "./icons.js";
import { h } from "./view-inputs.js";

const WIDTH = 600;
const HEIGHT = 220;
const FLOOR = HEIGHT - 20;
const TOP = 8;
const LABELS_MAX = 8;
const BAR_MAX = 28;
const PARTS = ["s0", "s1", "s2"];

const svg = (tag, key, attrs, extra = {}) => h(tag, key, "", { ns: SVG_NS, attrs, ...extra });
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
    return svg("rect", `r${part}`, {
      class: PARTS[part], x: String(x), y: String(y), width: String(tenth(width)), height: String(height), rx: "2",
    }, { kids: [svg("title", "t", {}, { text: `${bar.label}: ${bar.texts[part]} ${name}` })] });
  });
  const label = at % every === 0
    ? [svg("text", "x", { class: "ax", x: String(tenth(x + width / 2)), y: String(HEIGHT - 6), "text-anchor": "middle" }, { text: bar.label })]
    : [];
  return svg("g", `b${at}`, {}, { kids: [...rects, ...label] });
}

/** A chart of stacked bars, with a legend when it has more than one series. Its accessible
 * name carries every bar's numbers. Inputs: the node key and the checked component. Output:
 * the view node. */
export function chart(key, component) {
  const { title, series, bars } = component;
  const sums = bars.map((bar) => bar.values.reduce((sum, value) => sum + value, 0));
  const top = Math.max(1, ...sums) * 1.1;
  const slot = WIDTH / Math.max(1, bars.length);
  const drawing = svg("svg", "plot", {
    class: "chart-plot", viewBox: `0 0 ${WIDTH} ${HEIGHT}`, role: "img",
    "aria-label": [title, ...bars.map((bar) => words(series, bar))].join(". "),
  }, {
    kids: [
      svg("line", "floor", { class: "gl", x1: "0", x2: String(WIDTH), y1: String(FLOOR), y2: String(FLOOR) }),
      ...bars.map((bar, at) => column(component, bar, at, slot, top)),
    ],
  });
  const legend = series.length < 2 ? [] : [h("div", "legend", "chart-legend", {
    kids: series.map((name, at) => h("span", `l${at}`, "", {
      kids: [h("i", "i", PARTS[at]), h("span", "n", "", { text: name })],
    })),
  })];
  return h("figure", key, "chart", { kids: [h("figcaption", "title", "", { text: title }), ...legend, drawing] });
}
