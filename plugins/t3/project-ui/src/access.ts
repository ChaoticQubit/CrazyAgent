import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { choices, get, save, saveFullAccess } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { PolicyChoices, StoredPolicy, ToolchainRow } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf, declined, HIDDEN_SAVE_REFUSALS, option, titled, unread } from "./common.ts";
import { editorAct, editorChoices } from "./editor-access.ts";

type Level = { readonly value: string; readonly label: string; readonly means: string };
type Group = "access" | "network" | "toolchains" | "tool_cache" | "home_caches";
type Picked = { readonly access: string; readonly network: string; readonly allowed: ReadonlySet<string>; readonly cache: string; readonly homeCaches: string };
type Shown = { readonly held: StoredPolicy; readonly read: PolicyChoices };

const FULL_ACCESS_WARNING = "Agents run with your user's permissions: they can read your keys and change any file. Processes an agent starts outside its terminal can keep running after it stops. They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name.";
const CHANGED = "Agent access changed since you opened it. The page now shows the saved access; make your change again.";

const LEVELS: readonly Level[] = [
  { value: "sandboxed", label: "Sandboxed", means: "Edits only its own worktree and makes no git commits. Your keys and other folders stay out of reach." },
  { value: "own_branch", label: "Own branch", means: "Full git on its own branch in its own git folder. Its work reaches your branch only when you Accept." },
  { value: "full", label: "Full access", means: "Agents run with your user's permissions: they can read your keys and change any file." },
];
const NETWORKS: readonly Level[] = [
  { value: "open", label: "Open", means: "Public web addresses on any port, for programs that use the proxy CrazyAgent sets." },
  { value: "https", label: "Port 443 only", means: "Public web addresses on port 443, for programs that use the proxy CrazyAgent sets." },
  { value: "none", label: "None", means: "Only the model the agent runs on." },
];
const CACHES: readonly Level[] = [
  { value: "shared", label: "Shared by agents with the same access", means: "Only agents with the same account, access settings, folders and tool servers share downloads, but one can change what another installs." },
  { value: "per_agent", label: "One per agent", means: "No agent sees what another downloaded, but each downloads its own packages." },
];

const HOME_CACHES: readonly Level[] = [
  { value: "keep", label: "Keep", means: "An agent keeps its .cache and npm cache from start to start, even when a run on another account or with less access filled them, so tools download less." },
  { value: "clear_when_raised", label: "Clear when access is raised", means: "An agent loses its .cache and npm cache when it starts with more access than a run that filled them, so nothing a narrower run left there reaches a wider one. What it left on another account waits until it runs on that account again." },
  { value: "clear_every_launch", label: "Clear every launch", means: "An agent loses its .cache and npm cache at every start; tools download what they need again." },
];

let shown: Shown | null = null;
let draft: { readonly picked: Picked; readonly version: StoredPolicy["version"]; readonly group: Group } | null = null;
let note: { readonly group: Group; readonly words: string } | null = null;
let saved: Group | null = null;

const offered = (read: PolicyChoices): readonly Level[] =>
  LEVELS.filter((level) => read.levels.some((each) => each.id === level.value && each.unavailable === ""));

const usage = (tool: ToolchainRow): string => {
  if (tool.used) return tool.installed ? "Used by this project." : "Used by this project, not found in your home folder.";
  return tool.installed ? "Installed, not used by this project." : "Not found.";
};

const stored = (read: PolicyChoices): Picked => ({
  access: read.access,
  network: read.network,
  allowed: new Set(read.toolchains.filter((each) => each.allowed).map((each) => each.id)),
  cache: read.tool_cache,
  homeCaches: read.home_caches,
});

const same = (a: Picked, b: Picked): boolean =>
  a.access === b.access && a.network === b.network && a.cache === b.cache && a.homeCaches === b.homeCaches && a.allowed.size === b.allowed.size && [...a.allowed].every((id) => b.allowed.has(id));

const cards = (group: Group, list: readonly Level[], value: string): Tree[] =>
  list.map((each) => option(each.label, each.means, each.value === value, `${group}:${each.value}`));

const saving = (group: Group): Tree[] => [
  ...(note?.group !== group ? [] : [el({ kind: "notice", text: note.words, tone: "warning" })]),
  ...(draft?.group !== group ? [] : [row(
    button("Save agent access", "access-save", [], { look: "primary" }),
    button("Undo", "access-undo"),
    text("Not saved yet.", "muted"),
  )]),
];

function toolchains(rows: readonly ToolchainRow[], allowed: ReadonlySet<string>): Tree[] {
  if (rows.length === 0) return [];
  return [
    titled("Toolchains", saved === "toolchains"),
    el({ kind: "card" }, ...rows.map((each) => row(
      el({
        kind: "switch", id: `toolchain-${each.id}`, label: clean(each.label), on: allowed.has(each.id),
        change: { id: `toolchain:${each.id}`, inputs: [`toolchain-${each.id}`] },
      }),
      text(usage(each), "muted"),
    ))),
  ];
}

function toolCache(read: PolicyChoices, picked: Picked): Tree[] {
  const title = titled("Tool cache for uv and pnpm", saved === "tool_cache");
  if (read.tool_cache_unavailable !== "") return [title, text(clean(read.tool_cache_unavailable), "muted")];
  return [
    title,
    text(picked.access === "full"
      ? "Full access runs agents without a sandbox, so their tools use their own caches."
      : "When an agent's account, access settings, folders or tool servers change, its tools may download packages again.", "muted"),
    ...cards("tool_cache", CACHES, picked.cache),
  ];
}

function homeCaches(read: PolicyChoices, picked: Picked): Tree[] {
  const title = titled("Tool caches in agent homes", saved === "home_caches");
  if (read.home_caches_unavailable !== "") return [title, text(clean(read.home_caches_unavailable), "muted")];
  return [
    title,
    ...HOME_CACHES.map((each) => option(each.label, each.value === picked.homeCaches ? each.means : "", each.value === picked.homeCaches, `home_caches:${each.value}`)),
    el(
      { kind: "fold", title: "More about these caches", open: false },
      text("A new choice counts from an agent's next start. If CrazyAgent stops unexpectedly, running agents lose these caches. Caches kept elsewhere, such as pip, Go and Homebrew, are cleared at every start.", "muted"),
    ),
  ];
}

/** The Agent access section: the level, network, toolchains, tool cache and home caches every agent and
 * shell of the project runs under, with unsaved picks. Inputs: the host and the project id. Output: the
 * section's tree. */
export async function accessSection(host: Host, project: string): Promise<Tree> {
  shown = null;
  const held = await get(host, project);
  if (!held.ok) return stack(heading("Agent access"), ...unread("agent access", held.refusal));
  const read = await choices(host, project);
  if (!read.ok) return stack(heading("Agent access"), ...unread("the access level", read.refusal));
  shown = { held: held.value, read: read.value };
  if (draft !== null && draft.version !== held.value.version) {
    note = { group: draft.group, words: CHANGED };
    draft = null;
  }
  const levels = offered(read.value);
  const picked = draft?.picked ?? stored(read.value);
  const full = picked.access === "full";
  const unoffered = read.value.levels.filter((each) => each.unavailable !== "");
  const stale = levels.every((each) => each.value !== read.value.access);
  return stack(
    titled("Agent access", saved === "access"),
    ...(stale ? [el({ kind: "notice", text: "The saved access level can't run here, so agents don't start. Pick another and save.", tone: "warning" })] : []),
    ...cards("access", levels, picked.access),
    ...unoffered.map((each) => text(clean(each.unavailable), "muted")),
    ...(full ? [el({ kind: "notice", text: FULL_ACCESS_WARNING, tone: "warning" })] : []),
    ...saving("access"),
    titled("Network", saved === "network"),
    text(full
      ? "Full access runs agents without a sandbox, so this choice and the Sandbox folders don't apply."
      : "Your computer, your local network and cloud metadata addresses stay closed.", "muted"),
    ...cards("network", NETWORKS, picked.network),
    ...saving("network"),
    ...toolchains(read.value.toolchains, picked.allowed),
    ...saving("toolchains"),
    ...toolCache(read.value, picked),
    ...saving("tool_cache"),
    ...homeCaches(read.value, picked),
    ...saving("home_caches"),
    el(
      { kind: "fold", title: "What a change does to running agents", open: false },
      text("A change reaches each agent and shell when it next starts.", "muted"),
      text("Lowering the level, narrowing the network or turning a toolchain off stops the agents and shells running with more. Choosing one tool cache per agent stops the agents that share one. An agent with its own branch can't restart once the project is Sandboxed.", "muted"),
    ),
    ...(full || levels.every((each) => each.value !== "full") ? [] : [el(
      { kind: "fold", title: "What Full access allows", open: false },
      text(FULL_ACCESS_WARNING, "muted"),
    )]),
    ...editorChoices(held.value, draft !== null),
  );
}

type Choice = { readonly toolchain: string; readonly allowed: boolean };
type Policy = { readonly [key: string]: unknown; readonly toolchains?: readonly Choice[]; readonly tool_cache?: unknown; readonly home_caches?: unknown };

function composed({ held, read }: Shown, picked: Picked): string {
  const before = (held.policy === null ? {} : JSON.parse(held.policy)) as Policy;
  const changed = read.toolchains
    .filter((each) => picked.allowed.has(each.id) !== each.allowed)
    .map((each) => ({ toolchain: each.id, allowed: !each.allowed }));
  const kept = (before.toolchains ?? []).filter((each) => changed.every((next) => next.toolchain !== each.toolchain));
  const cache = before.tool_cache !== undefined || picked.cache !== read.tool_cache ? { tool_cache: picked.cache } : {};
  const home = before.home_caches !== undefined || picked.homeCaches !== read.home_caches ? { home_caches: picked.homeCaches } : {};
  return JSON.stringify({ ...before, access: picked.access, network: picked.network, toolchains: [...kept, ...changed], ...cache, ...home });
}

function change({ held, read }: Shown, group: Group, next: Partial<Picked>): void {
  const picked = { ...(draft?.picked ?? stored(read)), ...next };
  draft = same(picked, stored(read)) ? null : { picked, version: held.version, group };
}

/** Takes one pick into the unsaved ones, or nothing when the page does not offer it. Inputs:
 * what the page last drew, the pick's group and value and the named inputs. Output: none. */
function pick(at: Shown, group: string | undefined, value: string, inputs: { readonly [key: string]: string }): void {
  if (group === "access" && offered(at.read).some((each) => each.value === value)) change(at, "access", { access: value });
  if (group === "network" && NETWORKS.some((each) => each.value === value)) change(at, "network", { network: value });
  if (group === "tool_cache" && at.read.tool_cache_unavailable === "" && CACHES.some((each) => each.value === value)) change(at, "tool_cache", { cache: value });
  if (group === "home_caches" && at.read.home_caches_unavailable === "" && HOME_CACHES.some((each) => each.value === value)) change(at, "home_caches", { homeCaches: value });
  if (group !== "toolchain" || at.read.toolchains.every((each) => each.id !== value)) return;
  const allowed = new Set((draft?.picked ?? stored(at.read)).allowed);
  if (inputs[`toolchain-${value}`] === "true") allowed.add(value);
  else allowed.delete(value);
  change(at, "toolchains", { allowed });
}

async function commit(host: Host, project: string, at: Shown, picked: Picked, group: Group): Promise<void> {
  const { held, read } = at;
  const policy = composed(at, picked);
  const raised = picked.access === "full" && read.access !== "full";
  const done = raised
    ? await saveFullAccess(host, FULL_ACCESS_WARNING, project, policy, held.read_paths, held.hidden_paths, held.version)
    : await save(host, project, policy, held.read_paths, held.hidden_paths, held.version);
  if (done.ok) {
    draft = null;
    saved = group;
    return;
  }
  const code = codeOf(done.refusal);
  if (declined(code)) return;
  if (code === "stale_revision") draft = null;
  const words = code === "sandbox_full_unavailable_windows"
    ? "Full access isn't available on Windows in this version."
    : code === "stale_revision" ? CHANGED : HIDDEN_SAVE_REFUSALS[code] ?? `The access wasn't saved (${clean(code)}).`;
  note = { group, words };
}

/** Takes a pick, drops the unsaved picks or saves them through the owner's confirmation,
 * keeping the folders and every other stored setting. Inputs: the host, the project id, the
 * action id and the named inputs. Output: none. */
export async function accessAct(host: Host, project: string, id: string, inputs: { readonly [key: string]: string }): Promise<void> {
  if (shown === null) return;
  note = null;
  saved = null;
  if (await editorAct(host, project, id, inputs, draft !== null)) return;
  const at = id.indexOf(":");
  if (at > 0) pick(shown, id.slice(0, at), id.slice(at + 1), inputs);
  if (id === "access-undo") draft = null;
  if (id === "access-save" && draft !== null) await commit(host, project, shown, draft.picked, draft.group);
}
