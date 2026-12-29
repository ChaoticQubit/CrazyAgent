import { matches } from "./route.js";
import { shownGroups } from "./settings.js";

const APP_PLUGINS = "#/settings/app-plugins";
const NEW_PROJECT = "projects-ui";
const PAGE_SLOTS = Object.freeze(["tabs", "main"]);

/** The plugins the owner switched off, and what the frame lists and draws without them. A page
 * belongs to the plugin of its tab, else of its first part; Home belongs to none. Inputs: the
 * placement table, the table with the frame-drawn areas, the read of the app's plugins, or none,
 * and changed, run when what is off differs. Output: refresh, the two tables without what is
 * off, and the answers the frame asks. */
export function createSwitched({ places, settings, read, changed }) {
  let off = new Map();
  let tables = { places, settings };
  let reading = false;
  let again = false;

  const owner = (same) => places.find((row) => row.slot === "tabs" && same(row))
    ?? places.find((row) => row.slot === "main" && same(row));

  const offOwner = (same) => off.get(owner(same)?.plugin) ?? null;

  /** The name of the switched-off plugin a route's page belongs to, or null. */
  const away = (route) => (route.name === "home" ? null : offOwner((row) => matches(row.route, route)));

  const kept = (row) => !off.has(row.plugin)
    && !(PAGE_SLOTS.includes(row.slot) && row.route !== "home" && offOwner((other) => other.route === row.route) !== null);

  function take(rows) {
    const next = new Map(rows.filter((row) => row.state === "off").map((row) => [row.id, row.name]));
    if (next.size === off.size && [...next.keys()].every((id) => off.has(id))) return;
    off = next;
    tables = { places: places.filter(kept), settings: settings.filter(kept) };
    changed();
  }

  async function refresh() {
    if (read === undefined) return;
    again = reading;
    if (reading) return;
    reading = true;
    const rows = await read();
    reading = false;
    if (Array.isArray(rows)) take(rows);
    if (again) refresh();
  }

  const areasOf = (table) => shownGroups(table).flatMap((group) => group.areas.map(({ id }) => id));

  /** The Settings area to open for an asked one: the first listed while the asked one is left
   * out as switched off, else the asked one. */
  function area(asked) {
    const listed = areasOf(tables.settings);
    if (listed.includes(asked) || !areasOf(settings).includes(asked)) return asked;
    return listed[0] ?? asked;
  }

  /** What a page says in place of a switched-off one, or null. Inputs: the document and the
   * route. */
  function notice(document, route) {
    const name = away(route);
    if (name === null) return null;
    const box = document.createElement("section");
    box.className = "frame-page frame-off";
    const words = document.createElement("p");
    words.textContent = `The plugin "${name}" is switched off.`;
    const link = document.createElement("a");
    link.className = "btn";
    link.setAttribute("href", APP_PLUGINS);
    link.textContent = "Open App plugins";
    box.append(words, link);
    return box;
  }

  const lists = (route) => (route === null ? !off.has(NEW_PROJECT) : away(route) === null);

  return {
    refresh,
    area,
    notice,
    lists,
    places: () => tables.places,
    settings: () => tables.settings,
    hides: (row, route) => off.has(row.plugin) || (PAGE_SLOTS.includes(row.slot) && away(route) !== null),
    reachable: (targets) => targets.filter((target) => lists(target.route ?? null)),
  };
}
