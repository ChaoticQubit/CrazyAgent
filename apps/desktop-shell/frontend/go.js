import { formatRoute, parseRoute } from "./route.js";

const PREFIX = "go:";
const SEGMENT = /^[a-z0-9][a-z0-9-]{0,63}$/u;

/** The route an action id asks the frame to open, without calling the plugin: "go:home",
 * "go:settings:<area>" or "go:project:<tab>:<id>". Input: the action id. Output: the hash, or
 * null when the id is no navigation or names no route. */
export function hashForAction(id) {
  if (typeof id !== "string" || !id.startsWith(PREFIX)) return null;
  const [name, segment = "", ...rest] = id.slice(PREFIX.length).split(":");
  if (name === "home") return segment === "" ? formatRoute({ name: "home" }) : null;
  if (!SEGMENT.test(segment)) return null;
  if (name === "settings") return rest.length === 0 ? formatRoute({ name, area: segment }) : null;
  const project = rest.join(":");
  if (name !== "project" || project === "") return null;
  const hash = formatRoute({ name, id: project, tab: segment });
  return parseRoute(hash).name === "project" ? hash : null;
}
