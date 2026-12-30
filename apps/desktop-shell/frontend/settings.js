export const LATER_AREA = "later";
export const LATER_TITLE = "Coming in later builds";

const area = (id, label) => Object.freeze({ id, label });
const group = (title, ...areas) => Object.freeze({ title, areas: Object.freeze(areas) });

/** The Settings list in its groups. An area shows once a page is placed on it. */
export const SETTINGS_GROUPS = Object.freeze([
  group("Access", area("accounts", "Accounts"), area("pools", "Pools")),
  group("Agents",
    area("harnesses", "Harnesses"), area("plugins", "Plugins and skills"), area("process", "Process"),
    area("pack", "Pack"), area("memory", "Memory"), area("finished", "Finished agents"), area("quit", "Quitting"),
    area("master", "Master")),
  group("App",
    area("sandbox", "Sandbox"), area("service", "Service"), area("alerts", "Team alerts"), area("restore", "Restore 2.4"),
    area("terminal", "Terminal"), area("app-plugins", "App plugins")),
  group("You",
    area("theme", "Theme"), area("profile", "Profile"), area("updates", "Updates"), area("github", "GitHub"), area("home", "Projects folder"), area("notifications", "Notifications")),
]);

const PROJECT_TABS = Object.freeze([["project/conversation", "Conversation"], ["project/ide", "IDE"]]);

const MISSING = Object.freeze([
  "Run buttons for a project's Install and use commands.",
  "An activity feed grouped by goal, and a status for each roadmap item.",
  "The bundled RCLI harness. Agents run with Claude Code or Codex for now.",
  "A switch for each tool of an MCP server.",
  "Running agents and files in Go to anything.",
  "Recounting usage history, and a usage card for each project.",
  "Handing agents the setup pack: the code graph, context-mode and the bundled skills.",
  "The extension for your own editor.",
]);

/** Whether the table places a page on a route. */
const served = (places, route) => places.some((place) => place.slot === "main" && place.route === route);

/** The groups with only the areas a page is placed on, empty groups left out. Input: the
 * placement table. Output: the groups. */
export function shownGroups(places) {
  return SETTINGS_GROUPS
    .map(({ title, areas }) => ({ title, areas: areas.filter(({ id }) => served(places, `settings/${id}`)) }))
    .filter(({ areas }) => areas.length > 0);
}

/** What no build has yet, in two groups: the Settings areas and project tabs no page is placed
 * on, then what the placed pages still miss. Input: the placement table. Output: a title and
 * its names for each group that has any. */
export function laterGroups(places) {
  const areas = SETTINGS_GROUPS.flatMap((each) => each.areas)
    .filter(({ id }) => !served(places, `settings/${id}`)).map(({ label }) => label);
  const tabs = PROJECT_TABS.filter(([route]) => !served(places, route)).map(([, label]) => label);
  return [["New pages", [...areas, ...tabs]], ["More on the pages you have", [...MISSING]]].filter(([, names]) => names.length > 0);
}

/** The names of all that comes later. Input: the placement table. Output: the names in order. */
export const laterNames = (places) => laterGroups(places).flatMap(([, names]) => names);

/** The area Settings opens for an asked one: that one when a page is placed on it, else the
 * first placed one, else the later list. Inputs: the placement table and the asked area.
 * Output: the area id. */
export function openArea(places, asked) {
  if (asked === LATER_AREA || served(places, `settings/${asked}`)) return asked;
  return shownGroups(places)[0]?.areas[0].id ?? LATER_AREA;
}
