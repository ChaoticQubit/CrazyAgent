export const SVG_NS = "http://www.w3.org/2000/svg";
export const SVG_TAGS = Object.freeze(["svg", "path", "circle", "line", "polyline", "g", "rect", "title", "text"]);

const shape = (tag, attrs) => Object.freeze({ tag, attrs: Object.freeze(attrs) });

/** The fixed 24 by 24 line icons the shell draws, by name. Plugin data only picks a name. */
export const ICONS = Object.freeze({
  "circle-alert": Object.freeze([
    shape("circle", { cx: "12", cy: "12", r: "10" }),
    shape("line", { x1: "12", x2: "12", y1: "8", y2: "12" }),
    shape("line", { x1: "12", x2: "12.01", y1: "16", y2: "16" }),
  ]),
  "circle-check": Object.freeze([
    shape("circle", { cx: "12", cy: "12", r: "10" }),
    shape("path", { d: "m16 9-5.5 5.5L8 12" }),
  ]),
  "file": Object.freeze([
    shape("path", { d: "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2z" }),
    shape("path", { d: "M14 2v5a1 1 0 0 0 1 1h5" }),
  ]),
  "inbox": Object.freeze([
    shape("polyline", { points: "22 12 16 12 14 15 10 15 8 12 2 12" }),
    shape("path", { d: "M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z" }),
  ]),
  "info": Object.freeze([
    shape("circle", { cx: "12", cy: "12", r: "10" }),
    shape("path", { d: "M12 16v-4" }),
    shape("path", { d: "M12 8h.01" }),
  ]),
  "triangle-alert": Object.freeze([
    shape("path", { d: "m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3" }),
    shape("path", { d: "M12 9v4" }),
    shape("path", { d: "M12 17h.01" }),
  ]),
});

/** The shapes of one named icon. Input: any value. Output: the shapes, or null for a name
 * that is not an own key of the table, so a prototype key draws nothing. */
export function iconShapes(name) {
  return typeof name === "string" && Object.hasOwn(ICONS, name) ? ICONS[name] : null;
}
