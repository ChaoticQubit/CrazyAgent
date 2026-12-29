export const ROWS_MAX = 8;
export const QUERY_MAX = 100;
const AGENTS_MAX = 5;
const OPEN_AGENT = /^open:agent:([A-Za-z0-9_.-]+):([A-Za-z0-9_.-]+)$/u;
const OPEN_FILE = /^open:file:[0-9]+$/u;

function rank(query, label) {
  const wanted = query.trim().toLowerCase();
  const text = label.toLowerCase();
  if (text.startsWith(wanted)) return 0;
  if (text.includes(wanted)) return 1;
  return scattered(wanted, text) ? 2 : null;
}

/** Whether a text holds the query's characters, spaces aside, one after another. */
function scattered(wanted, text) {
  let from = 0;
  for (const letter of wanted) {
    if (letter.trim() === "") continue;
    const found = text.indexOf(letter, from);
    if (found === -1) return false;
    from = found + 1;
  }
  return true;
}

/** The best matches for a query: a prefix first, then text that contains it, then text with
 * its letters in order, each in the given order, at most ROWS_MAX. Inputs: the targets, each
 * with a label, and the query. Output: the matching targets. */
export function matchTargets(targets, query) {
  const asked = query.slice(0, QUERY_MAX);
  const ranks = [[], [], []];
  for (const target of targets) ranks[rank(asked, target.label)]?.push(target);
  return ranks.flat().slice(0, ROWS_MAX);
}

/** What the hidden Go to page found: the typed words it answers, the running agents, the
 * files and whether more match. Input: the page. Output: them, or null for no such page. */
export function liveRows(page) {
  const nodes = page?.nodes ?? [];
  const field = nodes.find((node) => node.component.kind === "field" && node.component.id === "find.query");
  if (field === undefined) return null;
  const found = { query: field.component.value, agents: [], files: [], cut: false };
  for (const node of nodes) {
    const { component } = node;
    if (component.kind === "text" && component.text.startsWith("More files match")) found.cut = true;
    if (component.kind === "text" && component.text.includes(" left out: ")) found.left = component.text;
    const id = component.action?.id;
    const name = (node.children ?? []).map((at) => nodes[at]?.component.text).find((text) => typeof text === "string");
    if (typeof id !== "string" || name === undefined) continue;
    const agent = OPEN_AGENT.exec(id);
    if (agent !== null) found.agents.push({ project: agent[1], id: agent[2], name });
    else if (OPEN_FILE.test(id)) found.files.push(name);
  }
  return found;
}

/** The rows Go to adds under its places: the running agents that match what is typed, then
 * the files the page found for it. Inputs: what was found and the query. Output: targets. */
export function liveTargets({ agents = [], files = [] }, query) {
  return [...matchTargets(agents, query).slice(0, AGENTS_MAX), ...files];
}

/** The projects a drawn sidebar page lists, read from its navigation rows. Input: the page,
 * or null. Output: each project's id and name. */
export function listedProjects(page) {
  const found = [];
  for (const node of page?.nodes ?? []) {
    const id = node.component.action?.id;
    if (typeof id !== "string" || !id.startsWith("go:project:overview:")) continue;
    const name = (node.children ?? []).map((at) => page.nodes[at]?.component.text).find((text) => typeof text === "string");
    if (name !== undefined) found.push({ id: id.slice("go:project:overview:".length), name });
  }
  return found;
}

/** Every place Go to lists: each project's tabs, Home, Metrics, the Settings areas and New
 * project. Inputs: the projects, the project tabs and the Settings groups. Output: the
 * targets, each with a label, a kind and either a route or an action. */
export function goToTargets(projects, tabs, groups) {
  const targets = projects.flatMap(({ id, name }) => tabs.map(({ segment, label }) => ({
    label: segment === "overview" ? name : `${name} / ${label}`,
    kind: segment === "overview" ? "Project" : "Project tab",
    route: { name: "project", id, tab: segment },
  })));
  targets.push({ label: "Home", kind: "Place", route: { name: "home" } }, { label: "Metrics", kind: "Place", route: { name: "metrics" } });
  for (const group of groups) {
    for (const { id, label } of group.areas) {
      targets.push({ label: `Settings / ${label}`, kind: "Settings", route: { name: "settings", area: id } });
    }
  }
  targets.push({ label: "New project", kind: "Action", action: "new-project" });
  return targets;
}

/** The Go to dialog: a search box over a list of places, arrow keys to move, Enter or a
 * click to go. Only trusted events act. Inputs: the document, the element to draw in, pick,
 * which runs the chosen target, and changed, called when the dialog opens or closes.
 * Output: open with the targets, close, and active. */
export function createGoTo({ document: doc, root, pick, changed, typed = () => {} }) {
  let shown = null;

  function el(tag, cls, text = null) {
    const node = doc.createElement(tag);
    node.className = cls;
    if (text !== null) node.textContent = text;
    return node;
  }

  function close() {
    if (shown === null) return false;
    const { backdrop, opener } = shown;
    shown = null;
    root.removeChild(backdrop);
    changed();
    if (opener?.isConnected) opener.focus();
    return true;
  }

  function choose(target) {
    if (target === undefined) return;
    close();
    pick(target);
  }

  function draw() {
    const { list, field, targets } = shown;
    shown.matches = [...matchTargets(targets, field.value), ...liveTargets(shown.extra, field.value)];
    shown.at = Math.min(shown.at, Math.max(0, shown.matches.length - 1));
    list.textContent = "";
    list.append(...shown.matches.map((target, index) => {
      const row = el("button", "go-to-row");
      row.setAttribute("type", "button");
      row.setAttribute("aria-selected", String(index === shown.at));
      row.append(el("span", "go-to-label", target.label), el("span", "muted", target.kind));
      row.addEventListener("click", (event) => {
        if (event.isTrusted === true) choose(target);
      });
      return row;
    }));
    if (shown.matches.length === 0) list.append(el("p", "muted", "No match"));
    if (shown.extra.note) list.append(el("p", "muted", shown.extra.note));
  }

  function step(event) {
    if (event.isTrusted !== true || shown === null) return;
    const count = shown.matches.length;
    if (event.key === "Enter") {
      event.preventDefault();
      choose(shown.matches[shown.at]);
    } else if ((event.key === "ArrowDown" || event.key === "ArrowUp") && count > 0) {
      event.preventDefault();
      shown.at = (shown.at + (event.key === "ArrowDown" ? 1 : count - 1)) % count;
      draw();
    }
  }

  function open(targets) {
    if (shown !== null) {
      shown.field.focus();
      return true;
    }
    const opener = doc.activeElement ?? null;
    const backdrop = el("div", "overlay-backdrop");
    const panel = el("div", "overlay-panel go-to");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("aria-label", "Go to");
    const field = el("input", "input");
    field.setAttribute("aria-label", "Go to");
    field.setAttribute("placeholder", "Go to");
    field.setAttribute("maxlength", String(QUERY_MAX));
    const list = el("div", "go-to-list");
    field.addEventListener("input", () => {
      shown.at = 0;
      draw();
      typed(field.value);
    });
    field.addEventListener("keydown", step);
    panel.append(field, list);
    backdrop.append(panel);
    root.append(backdrop);
    shown = { backdrop, field, list, targets, extra: {}, matches: [], at: 0, opener };
    draw();
    changed();
    field.focus();
    return true;
  }

  /** Adds or replaces what the hidden page found, while Go to is open. */
  function extend(extra) {
    if (shown === null) return;
    shown.extra = extra;
    draw();
  }

  return { open, close, extend, active: () => shown !== null };
}
