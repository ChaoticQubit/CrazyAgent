import { SVG_NS, iconShapes } from "./icons.js";
import { projectSections, projectTabs, tabOf } from "./places.js";
import { formatRoute, withSegment } from "./route.js";
import { LATER_AREA, LATER_TITLE, laterGroups, shownGroups } from "./settings.js";
import { TERMINAL_AREA } from "./terminal-settings.js";
import { THEME_AREA, applyTheme, readTheme, themeSection } from "./theme.js";

const LINKS = Object.freeze([
  { label: "Home", icon: "house", route: { name: "home" } },
  { label: "New project", icon: "folder-plus", route: null },
  { label: "Settings", icon: "settings", route: { name: "settings", area: "accounts" } },
  { label: "Metrics", icon: "trending-up", route: { name: "metrics" } },
]);

const COIL = "M59 5H5V59H59V15H15V49H49V22";
const SQUARES = Object.freeze([
  ["21.85", "25.05", "9.5", "rotate(24 26.6 29.8)"],
  ["33.75", "21.05", "6.5", "rotate(-16 37 24.3)"],
  ["32.8", "31.1", "7", "rotate(39 36.3 34.6)"],
  ["26.55", "37.75", "5.5", "rotate(-11 29.3 40.5)"],
]);

const UNSTARTED = Object.freeze(["wifi-off", "Background service not running"]);
const SERVICE = Object.freeze({
  starting: ["loader-circle", "Connecting to the background service"],
  connected: ["server", "Background service running"],
  host_failed: UNSTARTED,
  host_stopped: UNSTARTED,
  host_silent: ["wifi-off", "Background service not answering"],
  host_restarting: ["loader-circle", "Background service restarting"],
  host_leaving: ["loader-circle", "Background service restarting"],
  host_starting: ["loader-circle", "Background service starting"],
  refused: ["wifi-off", "Background service refused this window"],
  wire_mismatch: ["wifi-off", "Background service is from another build"],
});

/** Builds the frame's own sections, the ones no plugin draws: the brand, the sidebar links, the
 * line about the background service, the project tabs, the settings areas, the later list and
 * the theme choice, and applies the kept theme. Input: the document, the storage, whether this
 * is a Mac, the placement table, the table with the frame-drawn areas, what New project
 * does, the switched-off plugins' view of both tables, the terminal choices and what a theme pick
 * does besides.
 * Output: the section nodes and draw, link, clearMain and drawMain. */
export function createSections({ document: doc, storage, mac, places, settings, switched, newProject, terminal, themed }) {
  applyTheme(doc, readTheme(storage));
  let own = null;

  function el(tag, cls = "", text = null) {
    const node = doc.createElement(tag);
    if (cls !== "") node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  }

  const links = el("div", "frame-links");
  const tabs = el("nav", "frame-tabs");
  tabs.setAttribute("aria-label", "Sections");
  const areas = el("nav", "settings-nav");
  const later = el("section", "settings-later");
  later.setAttribute("aria-label", LATER_TITLE);

  function brandMark() {
    const mark = el("div", "frame-brand");
    const svg = shape("svg", { width: "24", height: "24", viewBox: "0 0 64 64", focusable: "false", "aria-hidden": "true" });
    svg.append(shape("path", { d: COIL, fill: "none", stroke: "currentColor", "stroke-width": "6" }));
    svg.append(...SQUARES.map(([x, y, side, transform]) =>
      shape("rect", { class: "brand-square", x, y, width: side, height: side, transform })));
    mark.append(svg, el("span", "", "CrazyAgent"));
    return mark;
  }

  const brand = brandMark();
  const foot = el("div", "frame-foot");
  foot.setAttribute("role", "status");
  let service = null;

  /** Says in the sidebar's foot how the background service is. Input: the link's state. */
  function sayService(state) {
    if (state === service) return;
    service = state;
    const [icon, words] = SERVICE[state] ?? UNSTARTED;
    foot.textContent = "";
    foot.append(glyph(icon), el("span", "", words));
  }

  function newProjectButton(label) {
    const button = el("button", "frame-link", label);
    button.setAttribute("type", "button");
    button.addEventListener("click", (event) => {
      if (event.isTrusted === true) newProject();
    });
    return button;
  }

  function link(label, target, current) {
    const anchor = el("a", "frame-link", label);
    anchor.setAttribute("href", formatRoute(target));
    if (current) anchor.setAttribute("aria-current", "page");
    return anchor;
  }

  function shape(tag, attrs) {
    const node = doc.createElementNS(SVG_NS, tag);
    for (const [name, value] of Object.entries(attrs)) node.setAttribute(name, value);
    return node;
  }

  function glyph(name) {
    const svg = shape("svg", {
      class: "icon", width: "16", height: "16", viewBox: "0 0 24 24", fill: "none", stroke: "currentColor",
      "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round", focusable: "false", "aria-hidden": "true",
    });
    svg.append(...iconShapes(name).map((part) => shape(part.tag, part.attrs)));
    return svg;
  }

  function drawLinks(route) {
    links.textContent = "";
    for (const { label, icon, route: kept } of LINKS) {
      const target = kept?.name === "settings" ? { name: "settings", area: switched.area(kept.area) } : kept;
      if (!switched.lists(target)) continue;
      const node = target === null ? newProjectButton(label) : link(label, target, target.name === route.name);
      node.insertBefore(glyph(icon), node.firstChild ?? null);
      links.append(node);
    }
  }

  function drawTabs(route) {
    tabs.textContent = "";
    if (route.name !== "project") return;
    for (const { segment, label, icon } of projectTabs(switched.places())) {
      const tab = link(label, withSegment(route, segment), tabOf(route.tab) === segment);
      tab.className = "tab";
      tab.insertBefore(glyph(icon), tab.firstChild ?? null);
      tabs.append(tab);
    }
  }

  function areaLink(label, target, current) {
    const anchor = link(label, target, current);
    anchor.className = "settings-nav-item";
    return anchor;
  }

  /** Lists the sections of the open project's Settings, or nothing on another tab and when
   * there is only one. Inputs: the project's route and the frame's body. */
  function drawSections(route, body) {
    const found = tabOf(route.tab) === "settings" ? projectSections(switched.places()) : [];
    if (found.length < 2) return;
    body.className = "frame-body with-sections";
    areas.setAttribute("aria-label", "Project settings");
    areas.append(...found.map(({ segment, label }) => areaLink(label, withSegment(route, segment), route.tab === segment)));
  }

  function drawAreas(route, body) {
    areas.textContent = "";
    body.className = "frame-body";
    if (route.name === "project") drawSections(route, body);
    if (route.name !== "settings") return;
    body.className = "frame-body with-areas";
    areas.setAttribute("aria-label", "Settings sections");
    const item = (id, label) => areaLink(label, { name: "settings", area: id }, route.area === id);
    for (const [at, group] of shownGroups(switched.settings()).entries()) {
      const box = el("div");
      const title = el("p", "settings-nav-title", group.title);
      title.setAttribute("id", `settings-group-${at}`);
      box.setAttribute("role", "group");
      box.setAttribute("aria-labelledby", `settings-group-${at}`);
      box.append(title, ...group.areas.map(({ id, label }) => item(id, label)));
      areas.append(box);
    }
    areas.append(item(LATER_AREA, LATER_TITLE));
  }

  /** Lists the sections anew where the list was scrolled to, the open one in sight. Inputs: the
   * route and the frame's body. */
  function redrawAreas(route, body) {
    const top = areas.scrollTop;
    drawAreas(route, body);
    areas.scrollTop = top;
    for (const box of areas.childNodes) {
      for (const node of [box, ...box.childNodes]) {
        if (node.getAttribute?.("aria-current") === "page") node.scrollIntoView({ block: "nearest" });
      }
    }
  }

  function drawLater(route, main) {
    if (route.name !== "settings" || route.area !== LATER_AREA) return;
    later.textContent = "";
    later.append(el("h2", "", LATER_TITLE));
    for (const [title, names] of laterGroups(settings)) {
      const list = el("ul", "settings-later-list");
      list.append(...names.map((name) => el("li", "", name)));
      later.append(el("h3", "", title), list);
    }
    main.append(later);
  }

  /** The areas the frame draws itself, since their choices are client state. */
  function drawOwn(route, main) {
    switched.refresh();
    const off = switched.notice(doc, route);
    if (off !== null) {
      own = off;
      main.append(own);
      return;
    }
    if (route.name !== "settings") return;
    if (route.area === THEME_AREA) own = themeSection(doc, storage, mac, themed);
    else if (route.area === TERMINAL_AREA && terminal !== undefined) own = terminal.section();
    else return;
    main.append(own);
  }

  sayService("starting");

  return {
    brand,
    foot,
    link: sayService,
    links,
    tabs,
    areas,
    draw(route, body) {
      drawLinks(route);
      drawTabs(route);
      redrawAreas(route, body);
    },
    clearMain(main) {
      if (later.parentNode === main) main.removeChild(later);
      if (own !== null && own.parentNode === main) main.removeChild(own);
    },
    drawMain(route, main) {
      drawLater(route, main);
      drawOwn(route, main);
    },
  };
}
