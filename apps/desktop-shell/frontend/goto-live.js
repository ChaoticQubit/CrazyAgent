import { hashForAction } from "./go.js";
import { liveRows } from "./goto.js";
import { fileTag } from "./tag.js";

const TYPED_MAX = 100;

function field(root, id) {
  if (typeof root.value === "string" && root.getAttribute?.("id")?.includes(id)) return root;
  for (const child of root.childNodes ?? []) {
    const found = field(child, id);
    if (found !== null) return found;
  }
  return null;
}

/** What Go to finds as it stays open: a page drawn out of sight gives its running agents and,
 * for the open project, the files that match what is typed; a chosen one opens that project's
 * Agents tab, a file tagged there. Inputs: the document, the placement table, running, which
 * gives the running plugins, the route now, how a page is put up and taken down, Go to, the terminals, the
 * places Go to lists and how a hash is opened. Output: `sync` as Go to opens or closes, `typed`,
 * `choose` for a picked target, `drawn` after a plugin's page is drawn and `moved` after the
 * route changes. */
export function createGoToLive({ document, places, running, route, matches, entryFor, release, goTo, terminals, listed, go }) {
  let entry = null;
  let asked = "";
  let answered = null;
  let waiting = null;

  function ask() {
    if (entry === null || answered === null || answered === asked) return;
    entry.plugin.handle?.act("find", { "find.query": asked });
  }

  function read(page) {
    const found = liveRows(page);
    if (found === null) return;
    answered = found.query;
    const named = new Map(listed().filter((each) => each.kind === "Project").map((each) => [each.route.id, each.label]));
    goTo.extend({
      agents: found.agents.map(({ project, id, name }) => ({
        label: name, kind: `Agent in ${named.get(project) ?? "a project"}`, action: "agent", project, id,
      })),
      files: found.query !== asked ? [] : found.files.map((path) => ({
        label: path, kind: "File", action: "file", project: route().id, path,
      })),
      note: found.query === asked ? [found.cut ? "More files match. Type more of the name." : "", found.left ?? ""].filter(Boolean).join(" ") : "",
    });
    ask();
  }

  function sync() {
    if (goTo.active() && entry === null) {
      const index = places.findIndex((place) => place.slot === "goto" && matches(place.route, route()));
      if (index < 0) return;
      asked = "";
      answered = null;
      entry = entryFor(index, document.createElement("div"));
      entry.read = read;
    } else if (!goTo.active() && entry !== null) {
      release(entry);
      entry = null;
    }
  }

  function typed(text) {
    asked = text.slice(0, TYPED_MAX);
    if (answered !== null && answered !== asked) read(entry?.plugin.last?.reply.page);
    ask();
  }

  function given(plugin) {
    const page = plugin.last.reply.page;
    if (waiting.id !== undefined) return plugin.handle?.act(`pick:${waiting.id}`, {}) === true;
    const words = fileTag(waiting.path);
    if (words === null) return true;
    const terminal = page.nodes.some(({ component }) => component.kind === "desktop_only" && component.feature === "terminal");
    if (terminal && terminals?.tag?.(waiting.project, words) === true) return true;
    const task = [...plugin.users].map((user) => field(user.wrap, "task.turn")).find((found) => found !== null);
    return plugin.handle?.act("tag:given", { path: waiting.path, typed: task?.value ?? "" }) === true;
  }

  /** Drops a chosen file or agent once the window shows anything but its Agents tab. */
  function moved() {
    const at = route();
    if (at.name !== "project" || at.id !== waiting?.project || at.tab !== "agents") waiting = null;
  }

  function drawn(plugin) {
    if (waiting === null || plugin.name !== "agents-ui" || plugin.page !== "agents") return;
    if (plugin.target.id !== waiting.project || plugin.last?.kind !== "drawn") return;
    const taken = waiting;
    if (given(plugin) && waiting === taken) waiting = null;
  }

  function choose(target) {
    if (target.action !== "agent" && target.action !== "file") return false;
    waiting = target;
    go(hashForAction(`go:project:agents:${target.project}`));
    for (const plugin of running()) drawn(plugin);
    return true;
  }

  return { sync, typed, choose, drawn, moved };
}
