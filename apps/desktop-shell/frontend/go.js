import { formatRoute, parseRoute } from "./route.js";

const PREFIX = "go:";
const SEGMENT = /^[a-z0-9][a-z0-9-]{0,63}$/u;
const COPY_ACTION = /^copy:([A-Z0-9-]{1,16})$/u;

/** The text a "copy:<code>" action id asks the frame to put on the clipboard. Only capitals,
 * digits and dashes pass, so a page cannot place a command or a line break there. Input: the
 * action id. Output: the code, or null when the id asks for no copy. */
export function codeForAction(id) {
  return typeof id === "string" ? COPY_ACTION.exec(id)?.[1] ?? null : null;
}

/** Puts the code of a "copy:<code>" press on the owner's clipboard, and says on the page when
 * that fails. Inputs: the action id, the document and the element that shows the failure. */
export function copyForAction(id, doc, note) {
  const code = codeForAction(id);
  if (code === null) return;
  const failed = () => { note.textContent = "Couldn't copy. Select the code instead."; };
  const written = doc.defaultView?.navigator?.clipboard?.writeText(code);
  if (written === undefined) failed();
  else written.catch(failed);
}

/** The route an action id asks the frame to open, without calling the plugin: "go:home",
 * "go:clone", "go:metrics", "go:settings:<area>" or "go:project:<tab>:<id>". Input: the action id.
 * Output: the hash, or
 * null when the id is no navigation or names no route. */
export function hashForAction(id) {
  if (typeof id !== "string" || !id.startsWith(PREFIX)) return null;
  const [name, segment = "", ...rest] = id.slice(PREFIX.length).split(":");
  if (name === "home" || name === "clone" || name === "metrics") return segment === "" ? formatRoute({ name }) : null;
  if (!SEGMENT.test(segment)) return null;
  if (name === "settings") return rest.length === 0 ? formatRoute({ name, area: segment }) : null;
  const project = rest.join(":");
  if (name !== "project" || project === "") return null;
  const hash = formatRoute({ name, id: project, tab: segment });
  return parseRoute(hash).name === "project" ? hash : null;
}
