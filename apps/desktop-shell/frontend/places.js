export const SLOTS = Object.freeze(["nav", "head", "tabs", "main", "overlay", "goto"]);
export const TARGETS = Object.freeze(["id", "tab", "area"]);
export const KEYS_HELP = Object.freeze({ plugin: "keys-help", page: "keys-help" });
const PLACES_MAX = 64;
const TEXT_MAX = 64;
const PLUGIN = /^[a-z0-9-]{1,64}$/u;
const ROUTE = /^(\*|home|metrics|clone|project\/\*|(project|settings)\/[a-z0-9][a-z0-9-]{0,63})$/u;
const KEYS = ["route", "slot", "plugin", "page", "label", "target"];

/** The order of a project's tabs, the only place it is set: Overview first, Settings last. A
 * tab row whose tab is not named here is refused. */
export const PROJECT_TAB_ORDER = Object.freeze([
  "overview", "conversation", "agents", "changes", "ide", "questions", "context", "process",
  "terminals", "metrics", "settings",
]);

/** The icon each project tab carries, by name from the shell's icon table. */
export const PROJECT_TAB_ICONS = Object.freeze({
  overview: "house", conversation: "message-square", agents: "bot", changes: "git-branch", ide: "file-code",
  questions: "inbox", context: "folder-open", process: "list-checks", terminals: "square-terminal",
  metrics: "trending-up", settings: "settings",
});

/** The project tabs that have a page, in the order shown. Input: a checked placement table.
 * Output: each tab's segment, label and icon. */
export function projectTabs(places) {
  const found = new Map();
  const rank = (place) => PROJECT_TAB_ORDER.indexOf(place.route.split("/")[1]);
  for (const place of places.filter((row) => row.slot === "tabs").sort((left, right) => rank(left) - rank(right))) {
    const [family, segment] = place.route.split("/");
    if (family !== "project" || found.has(segment)) continue;
    if (!places.some((other) => other.slot === "main" && other.route === place.route)) continue;
    found.set(segment, { segment, label: place.label, icon: PROJECT_TAB_ICONS[segment] });
  }
  return [...found.values()];
}

const SETTINGS_TAB = "settings";

/** The tab an address belongs to: every section of a project's Settings belongs to Settings,
 * any other tab to itself. Input: the address's tab. Output: the tab. */
export const tabOf = (tab) => (tab.startsWith(`${SETTINGS_TAB}-`) ? SETTINGS_TAB : tab);

/** The sections of a project's Settings, in the table's order: the page placed on the tab
 * itself, then one for each "settings-" address. Input: a checked placement table. Output: each
 * section's segment and label. */
export function projectSections(places) {
  const found = new Map();
  for (const { route, slot, label } of places) {
    const [family, segment] = route.split("/");
    if (slot !== "main" || family !== "project" || tabOf(segment) !== SETTINGS_TAB || found.has(segment)) continue;
    found.set(segment, { segment, label });
  }
  return [...found.values()];
}

/** The tab a project opens for an asked one: Settings when the asked section has no page, else
 * the asked one. Inputs: the placement table and the asked tab. Output: the tab. */
export function openTab(places, asked) {
  if (tabOf(asked) === asked) return asked;
  return projectSections(places).some(({ segment }) => segment === asked) ? asked : SETTINGS_TAB;
}

/** Throws when a placement belief is broken. Inputs: the belief and what it says. */
function invariant(condition, message) {
  if (!condition) throw new Error(`places invariant: ${message}`);
}

function checkRow(row) {
  invariant(typeof row === "object" && row !== null && !Array.isArray(row), "a row is an object");
  const own = Object.keys(row);
  invariant(own.length === KEYS.length && KEYS.every((key) => Object.hasOwn(row, key)), "a row has exactly its keys");
  invariant(typeof row.route === "string" && ROUTE.test(row.route), `${row.route} is a route pattern`);
  invariant(SLOTS.includes(row.slot), `${row.slot} is a slot`);
  invariant(row.slot !== "tabs" || /^(project|settings)\//u.test(row.route), "a tab row names a project or settings tab");
  invariant(typeof row.plugin === "string" && PLUGIN.test(row.plugin), `${row.plugin} is a bundle name`);
  const [family, segment] = row.route.split("/");
  invariant(row.slot !== "tabs" || family !== "project" || PROJECT_TAB_ORDER.includes(segment), `${segment} has a tab order`);
  for (const text of [row.page, row.label]) {
    invariant(typeof text === "string" && text.length > 0 && text.length <= TEXT_MAX, "page and label are short text");
  }
  invariant(row.target === null || TARGETS.includes(row.target), `${row.target} is a route parameter`);
}

/** Checks a placement table: at most 64 rows, each exactly route, slot, plugin, page, label
 * and target, and no two rows placing the same page in the same slot on the same route. Input:
 * the table. Output: the same table. */
export function checkPlaces(places) {
  invariant(Array.isArray(places) && places.length <= PLACES_MAX, "the table is a short list");
  const seen = new Set();
  for (const row of places) {
    checkRow(row);
    const id = [row.route, row.slot, row.plugin, row.page].join("|");
    invariant(!seen.has(id), `${id} is placed once`);
    seen.add(id);
  }
  return places;
}

/** The frozen placement table. Each row puts one bundled plugin's page in a slot on a route:
 * nav (sidebar), head (above the tabs), tabs (a tab's label), main (the column) or overlay (opened on
 * demand). The route "project/*" covers every tab of a project. */
export const PLACES = Object.freeze(checkPlaces([
  Object.freeze({
    route: "*", slot: "overlay", plugin: "keys-help", page: "keys-help", label: "Keyboard shortcuts", target: null,
  }),
  Object.freeze({ route: "*", slot: "goto", plugin: "projects-ui", page: "goto", label: "Go to", target: "id" }),
  Object.freeze({ route: "*", slot: "nav", plugin: "projects-ui", page: "nav", label: "Projects", target: null }),
  Object.freeze({ route: "project/*", slot: "head", plugin: "project-ui", page: "head", label: "Project", target: "id" }),
  Object.freeze({ route: "home", slot: "main", plugin: "first-run-ui", page: "setup", label: "Set up", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "dashboard-ui", page: "home", label: "Needs you", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "projects-ui", page: "projects", label: "Projects", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "dashboard-ui", page: "found", label: "Found folders", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "dashboard-ui", page: "setup", label: "Get set up", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "guide-ui", page: "home", label: "Learn CrazyAgent", target: null }),
  Object.freeze({ route: "home", slot: "main", plugin: "guide-ui", page: "offer", label: "Try the demo", target: null }),
  Object.freeze({ route: "project/context", slot: "tabs", plugin: "context-ui", page: "context", label: "Context", target: null }),
  Object.freeze({ route: "project/context", slot: "main", plugin: "context-ui", page: "context", label: "Context", target: "id" }),
  Object.freeze({ route: "project/process", slot: "tabs", plugin: "context-ui", page: "process", label: "Process", target: null }),
  Object.freeze({ route: "project/process", slot: "main", plugin: "context-ui", page: "process", label: "Process", target: "id" }),
  Object.freeze({ route: "settings/process", slot: "main", plugin: "context-ui", page: "settings", label: "Process", target: null }),
  Object.freeze({ route: "clone", slot: "main", plugin: "github-ui", page: "clone", label: "Clone from GitHub", target: null }),
  Object.freeze({ route: "settings/github", slot: "main", plugin: "github-ui", page: "account", label: "GitHub", target: null }),
  Object.freeze({ route: "settings/plugins", slot: "main", plugin: "mcp-ui", page: "servers", label: "MCP servers", target: null }),
  Object.freeze({ route: "settings/plugins", slot: "main", plugin: "packs-ui", page: "skills", label: "Skills and hooks", target: null }),
  Object.freeze({ route: "settings/memory", slot: "main", plugin: "memory-ui", page: "notes", label: "Memory", target: null }),
  Object.freeze({ route: "settings/home", slot: "main", plugin: "settings-ui", page: "home", label: "Projects folder", target: null }),
  Object.freeze({ route: "settings/notifications", slot: "main", plugin: "settings-ui", page: "notify", label: "Notifications", target: null }),
  Object.freeze({ route: "settings/app-plugins", slot: "main", plugin: "settings-ui", page: "plugins", label: "App plugins", target: null }),
  Object.freeze({ route: "settings/profile", slot: "main", plugin: "settings-ui", page: "profile", label: "Profile", target: null }),
  Object.freeze({ route: "settings/quit", slot: "main", plugin: "settings-ui", page: "quit", label: "Quitting", target: null }),
  Object.freeze({ route: "settings/sandbox", slot: "main", plugin: "settings-ui", page: "sandbox", label: "Sandbox", target: null }),
  Object.freeze({ route: "settings/service", slot: "main", plugin: "settings-ui", page: "service", label: "Service", target: null }),
  Object.freeze({ route: "settings/updates", slot: "main", plugin: "settings-ui", page: "updates", label: "Updates", target: null }),
  Object.freeze({ route: "project/questions", slot: "tabs", plugin: "questions-ui", page: "tab", label: "Questions", target: "id" }),
  Object.freeze({ route: "project/questions", slot: "main", plugin: "questions-ui", page: "questions", label: "Questions", target: "id" }),
  Object.freeze({ route: "settings/harnesses", slot: "main", plugin: "installers-ui", page: "harnesses", label: "Harnesses", target: null }),
  Object.freeze({
    route: "project/overview", slot: "tabs", plugin: "project-ui", page: "overview", label: "Overview", target: "id",
  }),
  Object.freeze({ route: "project/overview", slot: "main", plugin: "projects-ui", page: "runs", label: "Research and planning", target: "id" }),
  Object.freeze({
    route: "project/overview", slot: "main", plugin: "project-ui", page: "overview", label: "Overview", target: "id",
  }),
  Object.freeze({ route: "project/overview", slot: "main", plugin: "github-ui", page: "publish", label: "GitHub", target: "id" }),
  Object.freeze({
    route: "project/settings", slot: "tabs", plugin: "project-ui", page: "settings", label: "Settings", target: "id",
  }),
  Object.freeze({
    route: "project/settings", slot: "main", plugin: "project-ui", page: "settings", label: "General", target: "id",
  }),
  Object.freeze({ route: "project/settings-overview", slot: "main", plugin: "project-ui", page: "settings-overview", label: "Overview", target: "id" }),
  Object.freeze({ route: "project/settings-pool", slot: "main", plugin: "project-ui", page: "settings-pool", label: "Pool", target: "id" }),
  Object.freeze({ route: "project/settings-mcp", slot: "main", plugin: "mcp-ui", page: "servers", label: "MCP servers", target: "id" }),
  Object.freeze({ route: "project/settings-skills", slot: "main", plugin: "packs-ui", page: "skills", label: "Skills and hooks", target: "id" }),
  Object.freeze({ route: "project/settings-memory", slot: "main", plugin: "memory-ui", page: "notes", label: "Memory", target: "id" }),
  Object.freeze({ route: "project/settings-access", slot: "main", plugin: "project-ui", page: "settings-access", label: "Agent access", target: "id" }),
  Object.freeze({ route: "project/settings-sandbox", slot: "main", plugin: "project-ui", page: "settings-sandbox", label: "Sandbox", target: "id" }),
  Object.freeze({ route: "project/settings-github", slot: "main", plugin: "github-ui", page: "rules", label: "GitHub", target: "id" }),
  Object.freeze({ route: "project/settings-remove", slot: "main", plugin: "project-ui", page: "settings-remove", label: "Remove project", target: "id" }),
  Object.freeze({ route: "project/ide", slot: "tabs", plugin: "ide-ui", page: "ide", label: "IDE", target: "id" }),
  Object.freeze({ route: "project/ide", slot: "main", plugin: "ide-ui", page: "ide", label: "IDE", target: "id" }),
  Object.freeze({ route: "project/terminals", slot: "tabs", plugin: "terminals-ui", page: "tab", label: "Terminals", target: "id" }),
  Object.freeze({ route: "project/terminals", slot: "main", plugin: "terminals-ui", page: "terminals", label: "Terminals", target: "id" }),
  Object.freeze({ route: "metrics", slot: "main", plugin: "usage-ui", page: "metrics", label: "Metrics", target: null }),
  Object.freeze({
    route: "settings/accounts", slot: "main", plugin: "models-ui", page: "accounts", label: "Accounts", target: null,
  }),
  Object.freeze({
    route: "settings/pools", slot: "main", plugin: "models-ui", page: "pools", label: "Pools", target: null,
  }),
  Object.freeze({
    route: "settings/pools", slot: "main", plugin: "usage-ui", page: "spend", label: "Free resets", target: null,
  }),
  Object.freeze({ route: "project/agents", slot: "tabs", plugin: "agents-ui", page: "agents", label: "Agents", target: null }),
  Object.freeze({ route: "project/agents", slot: "main", plugin: "guide-ui", page: "demo", label: "Demo guide", target: "id" }),
  Object.freeze({ route: "project/agents", slot: "main", plugin: "agents-ui", page: "agents", label: "Agents", target: "id" }),
  Object.freeze({ route: "project/changes", slot: "tabs", plugin: "changes-ui", page: "changes", label: "Changes", target: null }),
  Object.freeze({ route: "project/changes", slot: "main", plugin: "changes-ui", page: "changes", label: "Changes", target: "id" }),
  Object.freeze({ route: "settings/finished", slot: "main", plugin: "agents-ui", page: "cleanup", label: "Finished agents", target: null }),
]));
