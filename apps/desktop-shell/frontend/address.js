import { openArea } from "./settings.js";
import { openTab } from "./places.js";
import { formatRoute, parseRoute } from "./route.js";

export const LAST_PROJECT_KEY = "crazyagent.last-project";
const PROJECT_ID_MAX = 256;

/** The open route. Reading a hash settles it on a page that exists, rewrites the address to
 * its canonical form and stores the last project. Inputs: the placement table, the table with
 * the frame-drawn areas, those areas' names, the history and the storage. Output: route, hash
 * and read, which answers whether the address changed. */
export function createAddress({ places, settings, own, history, storage }) {
  let route = parseRoute("");

  function saveLastProject() {
    if (route.name !== "project" || route.id.length > PROJECT_ID_MAX) return;
    try {
      storage.setItem(LAST_PROJECT_KEY, route.id);
    } catch {
      return;
    }
  }

  return Object.freeze({
    route: () => route,
    hash: () => formatRoute(route),

    read(hash) {
      const before = formatRoute(route);
      route = parseRoute(hash);
      if (route.name === "settings") route = { name: "settings", area: openArea(own.includes(route.area) ? settings : places, route.area) };
      if (route.name === "project") route = { ...route, tab: openTab(places, route.tab) };
      const canonical = formatRoute(route);
      if (hash !== canonical) history.replaceState(null, "", canonical);
      saveLastProject();
      return canonical !== before;
    },
  });
}
