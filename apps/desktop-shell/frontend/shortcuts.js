import { dispatch } from "./keys.js";
import { KEYS_HELP, projectTabs } from "./places.js";
import { formatRoute, withSegment } from "./route.js";

const LAYERED = new Set(["go-to", "keys-help", "close"]);

/** What the app's shortcuts do. While something covers the frame only those that open over it
 * or close it run, and none while the owner is being asked. Inputs: the key table, the
 * document, the address bar, the history, the open route, the switched-off plugins, the
 * overlays, Go to, what Go to lists, asking, whether the owner is being asked, and newProject.
 * Output: the handler of a keydown. */
export function createShortcuts({ table, document, location, history, route, switched, overlays, goTo, listed, asking, newProject }) {
  const actions = {
    "go-to": () => overlays.count() === 0 && goTo.open(listed()),
    "keys-help": () => !goTo.active() && overlays.open(KEYS_HELP.plugin, KEYS_HELP.page),
    close: () => goTo.close() || overlays.closeTop(),
    "new-project": () => newProject(),
    settings: () => {
      location.hash = formatRoute({ name: "settings", area: switched.area("accounts") });
      return true;
    },
    history: (key) => {
      if (key === "[") history.back();
      else history.forward();
      return true;
    },
    tab: (key) => {
      const tab = route().name === "project" ? projectTabs(switched.places())[Number(key) - 1] : undefined;
      if (tab === undefined) return false;
      location.hash = formatRoute(withSegment(route(), tab.segment));
      return true;
    },
  };

  return (event) => {
    if (asking()) return false;
    const covered = overlays.count() > 0 || goTo.active()
      || document.querySelector?.(".page-overlay") != null;
    return dispatch(table, event, (action, pressed) => (covered && !LAYERED.has(action) ? false : actions[action](pressed)));
  };
}
