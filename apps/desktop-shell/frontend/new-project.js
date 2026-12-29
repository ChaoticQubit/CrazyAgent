import { formatRoute } from "./route.js";

/** The wish for a new project: asked from anywhere, it goes Home and presses New project once
 * the Home page is drawn, and is forgotten when the owner goes elsewhere. Inputs: the open
 * route, the pool and how a hash is opened. Output: ask, start and follow. */
export function createNewProject({ route, pool, open }) {
  let wanted = false;

  function start() {
    if (!wanted || route().name !== "home") return;
    const home = pool.find("projects-ui", "projects");
    if (home?.last?.kind === "drawn" && home.handle?.act("new:open", {}) === true) wanted = false;
  }

  return Object.freeze({
    start,

    ask() {
      wanted = true;
      open(formatRoute({ name: "home" }));
      start();
      return true;
    },

    follow() {
      if (route().name !== "home") wanted = false;
      else start();
    },
  });
}
