/** The most pixels one line of a sheet's text takes. */
export const LINE_PX = 20;
const ARROW_PX = 40;

/** Follows which parts of a scrolling element have been on screen. A line the lower edge may cut
 * is not counted. What was seen stays so only while it is laid out as it was: another width
 * forgets all of it, a child that moved or changed its height all from that child on.
 * Input: the element.
 * Output: look, which measures it now and answers what is unseen: null for nothing, else whether
 * it starts above the view and whether the view is too low to read in; keep, which counts what
 * the last look measured as seen; forget; to, which gives the place a key scrolls to, never past
 * the first unseen line; and turned, which gives the place a wheel stops at when its own step
 * would skip a line, else null. */
export function createSeen(node) {
  let ranges = [];
  let laid = null;
  let shown = null;

  function layout() {
    const kids = [...(node.children ?? [])].map((kid) => [kid.offsetTop - node.offsetTop, kid.offsetHeight]);
    return { width: node.clientWidth, height: node.scrollHeight, kids };
  }

  /** The place from which on the layout is not the one before. Inputs: both layouts. */
  function changedFrom(before, now) {
    if (before.width !== now.width || before.kids.length !== now.kids.length) return 0;
    const at = now.kids.findIndex(([top, height], kid) => top !== before.kids[kid][0] || height !== before.kids[kid][1]);
    if (at >= 0) return Math.min(now.kids[at][0], before.kids[at][0]);
    return before.height === now.height ? Infinity : 0;
  }

  function joined(all) {
    const out = [];
    for (const [from, to] of all.sort((a, b) => a[0] - b[0])) {
      const last = out.at(-1);
      if (last !== undefined && from - last[1] <= 1) last[1] = Math.max(last[1], to);
      else out.push([from, to]);
    }
    return out;
  }

  /** Where the first unseen line starts, or null when nothing is unseen. */
  function gap(seen) {
    const [first] = seen;
    const at = first === undefined || first[0] > 1 ? 0 : first[1];
    return node.scrollHeight - at <= 1 ? null : at;
  }

  function look() {
    const now = layout();
    const from = laid === null ? 0 : changedFrom(laid, now);
    ranges = ranges.map(([top, end]) => [top, Math.min(end, from)]).filter(([top, end]) => end > top);
    laid = now;
    const { scrollTop: top, clientHeight: view, scrollHeight: all } = node;
    const low = !(all - view <= 1 || view >= 2 * LINE_PX);
    shown = low ? null : [top, all - view - top <= 1 ? all : top + view - LINE_PX];
    const at = gap(joined([...ranges, ...(shown === null ? [] : [shown])].map((range) => [...range])));
    return at === null ? null : { above: at < top, low };
  }

  function keep() {
    if (shown !== null) ranges = joined([...ranges, shown]);
    shown = null;
  }

  function forget() {
    ranges = [];
    shown = null;
  }

  /** The most one step scrolls, the last place, and where a step down or up ends. */
  function steps() {
    const { scrollTop: top, clientHeight: view, scrollHeight: all } = node;
    const end = Math.max(0, all - view);
    const unseen = gap(ranges);
    const down = (step) => Math.min(top + step, end, unseen !== null && unseen >= top ? unseen : end);
    return { page: Math.max(1, view - LINE_PX), end, unseen, down, up: (step) => Math.max(0, top - step) };
  }

  function turned(by) {
    const { page, end, down, up } = steps();
    const place = by > 0 ? down(Math.min(by, page)) : up(Math.min(-by, page));
    return place === Math.max(0, Math.min(node.scrollTop + by, end)) ? null : place;
  }

  function to(key, back) {
    const { page, end, unseen, down, up } = steps();
    const arrow = Math.min(ARROW_PX, page);
    if (key === "ArrowDown") return down(arrow);
    if (key === "ArrowUp") return up(arrow);
    if (key === "PageDown" || (key === " " && !back)) return down(page);
    if (key === "PageUp" || key === " ") return up(page);
    if (key === "Home") return 0;
    return key === "End" ? Math.min(end, unseen ?? end) : null;
  }

  return Object.freeze({ look, keep, forget, to, turned });
}
