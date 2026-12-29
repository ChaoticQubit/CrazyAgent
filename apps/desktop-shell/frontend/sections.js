import { SVG_NS, iconShapes } from "./icons.js";
import { projectTabs } from "./places.js";
import { formatRoute, withSegment } from "./route.js";
import { LATER_AREA, LATER_TITLE, laterNames, shownGroups } from "./settings.js";
import { THEME_AREA, applyTheme, readTheme, themeSection } from "./theme.js";

const LINKS = Object.freeze([
  { label: "Home", route: { name: "home" } },
  { label: "Metrics", route: { name: "metrics" } },
  { label: "Settings", route: { name: "settings", area: "accounts" } },
]);

/** Builds the frame's own sections, the ones no plugin draws: the sidebar links, the project
 * tabs, the settings areas, the later list and the theme choice, and applies the kept theme.
 * Input: the document, the storage, whether this is a Mac, the placement table and the table
 * with the theme area. Output: the section nodes and draw, clearMain and drawMain. */
export function createSections({ document: doc, storage, mac, places, settings }) {
  applyTheme(doc, readTheme(storage));
  let theme = null;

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
  areas.setAttribute("aria-label", "Settings sections");
  const later = el("section", "settings-later");
  later.setAttribute("aria-label", LATER_TITLE);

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
    for (const entry of LINKS) links.append(link(entry.label, entry.route, entry.route.name === route.name));
  }

  function drawTabs(route) {
    tabs.textContent = "";
    if (route.name !== "project") return;
    for (const { segment, label, icon } of projectTabs(places)) {
      const tab = link(label, withSegment(route, segment), route.tab === segment);
      tab.className = "tab";
      tab.insertBefore(glyph(icon), tab.firstChild ?? null);
      tabs.append(tab);
    }
  }

  function drawAreas(route, body) {
    areas.textContent = "";
    body.className = route.name === "settings" ? "frame-body with-areas" : "frame-body";
    if (route.name !== "settings") return;
    const item = (id, label) => {
      const anchor = link(label, { name: "settings", area: id }, route.area === id);
      anchor.className = "settings-nav-item";
      return anchor;
    };
    for (const [at, group] of shownGroups(settings).entries()) {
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

  function drawLater(route, main) {
    if (route.name !== "settings" || route.area !== LATER_AREA) return;
    later.textContent = "";
    const list = el("ul", "settings-later-list");
    list.append(...laterNames(settings).map((name) => el("li", "", name)));
    later.append(el("h2", "", LATER_TITLE), list);
    main.append(later);
  }

  function drawTheme(route, main) {
    if (route.name !== "settings" || route.area !== THEME_AREA) return;
    theme = themeSection(doc, storage, mac);
    main.append(theme);
  }

  return {
    links,
    tabs,
    areas,
    draw(route, body) {
      drawLinks(route);
      drawTabs(route);
      drawAreas(route, body);
    },
    clearMain(main) {
      if (later.parentNode === main) main.removeChild(later);
      if (theme !== null && theme.parentNode === main) main.removeChild(theme);
    },
    drawMain(route, main) {
      drawLater(route, main);
      drawTheme(route, main);
    },
  };
}
