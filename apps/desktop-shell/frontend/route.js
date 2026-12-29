export const DEFAULT_TAB = "overview";
export const DEFAULT_AREA = "accounts";
export const HOME = Object.freeze({ name: "home" });
const METRICS = Object.freeze({ name: "metrics" });
const CLONE = Object.freeze({ name: "clone" });
const ID_CHARS_MAX = 256;
const SEGMENT = /^[a-z0-9][a-z0-9-]{0,63}$/u;
const CONTROL = /[\u0000-\u001f\u007f]/u;

/** Throws when a route belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`route invariant: ${message}`);
}

function decode(part) {
  try {
    return decodeURIComponent(part);
  } catch {
    return null;
  }
}

function projectRoute(parts) {
  if (parts.length < 2 || parts.length > 3) return HOME;
  const id = decode(parts[1]);
  const tab = parts[2] ?? DEFAULT_TAB;
  const named = id !== null && id.length > 0 && id.length <= ID_CHARS_MAX && !CONTROL.test(id);
  return named && SEGMENT.test(tab) ? { name: "project", id, tab } : HOME;
}

/** Reads a location hash into a route. An unknown or malformed hash, or anything that is
 * not text, goes Home; a missing project tab or settings area takes the first one. Input: the
 * hash, such as "#/project/p1/changes". Output: the route. */
export function parseRoute(hash) {
  if (typeof hash !== "string") return HOME;
  const path = hash.replace(/^#/u, "").split("?", 1)[0];
  const parts = path.split("/");
  if (parts.shift() !== "") return HOME;
  if (parts.at(-1) === "") parts.pop();
  if (parts.length === 0 || parts.some((part) => part === "")) return HOME;
  if (parts.length === 1 && parts[0] === "home") return HOME;
  if (parts[0] === "project") return projectRoute(parts);
  if (parts[0] === "settings" && parts.length <= 2) {
    const area = parts[1] ?? DEFAULT_AREA;
    return SEGMENT.test(area) ? { name: "settings", area } : HOME;
  }
  if (parts.length === 1 && parts[0] === "clone") return CLONE;
  return parts.length === 1 && parts[0] === "metrics" ? METRICS : HOME;
}

/** Writes a route as a location hash, the inverse of parseRoute. Input: the route. Output:
 * a hash starting with "#/". */
export function formatRoute(route) {
  if (route.name === "project") {
    invariant(route.id.length > 0 && SEGMENT.test(route.tab), "a project route has an id and a tab");
    return `#/project/${encodeURIComponent(route.id)}/${route.tab}`;
  }
  if (route.name === "settings") {
    invariant(SEGMENT.test(route.area), "a settings route has an area");
    return `#/settings/${route.area}`;
  }
  if (route.name === "metrics") return "#/metrics";
  if (route.name === "clone") return "#/clone";
  invariant(route.name === "home", "a route is home, metrics, clone, a project or settings");
  return "#/home";
}

/** The key a placement pattern is matched against: "home", "project/<tab>" or
 * "settings/<area>". Input: the route. Output: the key. */
export function routeKey(route) {
  if (route.name === "project") return `project/${route.tab}`;
  if (route.name === "settings") return `settings/${route.area}`;
  return route.name === "metrics" || route.name === "clone" ? route.name : "home";
}

/** Whether a placement pattern covers a route: "*" covers every route, "project/*" every tab
 * of a project, else the key must equal the pattern. Inputs: the pattern and the route.
 * Output: the answer. */
export function matches(pattern, route) {
  if (pattern === "project/*") return route.name === "project";
  return pattern === "*" || pattern === routeKey(route);
}

/** The route of the same family and project with another tab or area. Inputs: a project or
 * settings route and the segment. Output: the route. */
export function withSegment(route, segment) {
  invariant(SEGMENT.test(segment), "a segment is lower-case words");
  invariant(route.name === "project" || route.name === "settings", "only a project or settings route has segments");
  return route.name === "project" ? { ...route, tab: segment } : { ...route, area: segment };
}
