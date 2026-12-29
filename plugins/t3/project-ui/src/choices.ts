import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { choices, save, saveFullAccess } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import type { PolicyChoices, StoredPolicy, ToolchainRow } from "../../../../crates/sdk/ts/src/generated/project_policy.ts";
import { button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

type Level = { readonly value: string; readonly label: string; readonly means: string };

const FULL_ACCESS_WARNING = "Agents run with your user's permissions: they can read your keys and change any file. Processes an agent starts outside its terminal can keep running after it stops. They can also act as you in CrazyAgent, such as asking or answering questions in another agent's name.";

const LEVELS: readonly Level[] = [
  { value: "sandboxed", label: "Sandboxed", means: "Sandboxed: edits only its own worktree; no git commits; your keys and other folders stay out of reach." },
  { value: "own_branch", label: "Own branch", means: "Own branch: full git on its own branch in its own git folder; its work reaches your branch only when you Accept." },
  { value: "full", label: "Full access", means: `Full access: ${FULL_ACCESS_WARNING}` },
];
const NETWORKS: readonly Level[] = [
  { value: "open", label: "Open", means: "Open: public web addresses on any port, for programs that use the proxy CrazyAgent sets." },
  { value: "https", label: "Port 443 only", means: "Port 443 only: public web addresses on port 443, for programs that use the proxy CrazyAgent sets." },
  { value: "none", label: "None", means: "None: only the model the agent runs on." },
];

let shown: PolicyChoices | null = null;
let note = "";

/** Drops what the section last drew. Input: none. Output: none. */
export function forgetChoices(): void {
  shown = null;
  note = "";
}

const offered = (read: PolicyChoices): readonly Level[] =>
  LEVELS.filter((level) => read.levels.some((each) => each.id === level.value && each.unavailable === ""));

const usage = (row: ToolchainRow): string => {
  if (row.used) return row.installed ? "used by this project" : "used by this project, not found in your home folder";
  return row.installed ? "installed, not used by this project" : "not found";
};

function segmented(id: string, label: string, list: readonly Level[], value: string): Tree {
  return el({
    kind: "segmented", id, label, choices: list.map((each) => ({ value: each.value, label: each.label })),
    selected: Math.max(0, list.findIndex((each) => each.value === value)),
  });
}

/** The access section: the level, network and toolchains every agent and shell of the
 * project runs under. Inputs: the host and the project id. Output: the section's tree. */
export async function choicesSection(host: Host, project: string): Promise<Tree> {
  const read = await choices(host, project);
  if (!read.ok) {
    shown = null;
    return stack(
      heading("Access level and network"),
      el({ kind: "load_error", text: `Couldn't load the access level. (${clean(codeOf(read.refusal))})` }),
      button("Try again", "retry"),
    );
  }
  shown = read.value;
  const levels = offered(read.value);
  const unoffered = read.value.levels.filter((each) => each.unavailable !== "");
  const stale = levels.every((each) => each.value !== read.value.access);
  return stack(
    heading("Access level and network"),
    ...(note === "" ? [] : [el({ kind: "notice", text: note, tone: "warning" })]),
    ...(stale ? [el({ kind: "notice", text: "The saved access level can't run here, so agents don't start. Pick another and save.", tone: "warning" })] : []),
    segmented("access", "Access", levels, read.value.access),
    ...levels.map((each) => text(each.means, "muted")),
    ...unoffered.map((each) => text(clean(each.unavailable), "muted")),
    segmented("network", "Network", NETWORKS, read.value.network),
    ...NETWORKS.map((each) => text(each.means, "muted")),
    text("Your computer, your local network and cloud metadata addresses stay closed.", "muted"),
    text("Full access runs agents without a sandbox, so the network choice and the folders below do not apply to it.", "muted"),
    text("Lowering the level, narrowing the network or turning a toolchain off stops the agents and shells running with more. An agent with its own branch can't restart once the project is Sandboxed. Programs a Full access agent started outside its terminal may live on.", "muted"),
    text("Toolchains agents may use", "muted"),
    ...read.value.toolchains.map((row) =>
      el({ kind: "switch", id: `toolchain-${row.id}`, label: `${clean(row.label)} (${usage(row)})`, on: row.allowed })),
    text("A change reaches each agent and shell when it next starts.", "muted"),
    button("Save access", "access-save", ["access", "network", ...read.value.toolchains.map((row) => `toolchain-${row.id}`)]),
  );
}

type Choice = { readonly toolchain: string; readonly allowed: boolean };
type Policy = { readonly [key: string]: unknown; readonly toolchains?: readonly Choice[] };

function composed(held: StoredPolicy, read: PolicyChoices, inputs: { readonly [key: string]: string }): string {
  const before = (held.policy === null ? {} : JSON.parse(held.policy)) as Policy;
  const changed = read.toolchains
    .filter((row) => inputs[`toolchain-${row.id}`] !== undefined && (inputs[`toolchain-${row.id}`] === "true") !== row.allowed)
    .map((row) => ({ toolchain: row.id, allowed: !row.allowed }));
  const kept = (before.toolchains ?? []).filter((each) => changed.every((next) => next.toolchain !== each.toolchain));
  return JSON.stringify({
    ...before,
    access: inputs.access ?? read.access,
    network: inputs.network ?? read.network,
    toolchains: [...kept, ...changed],
  });
}

/** Saves the access section as typed, through the owner's confirmation, keeping the folders
 * and every other stored setting. Inputs: the host, the project id, the stored policy the
 * page drew and the named inputs. Output: none. */
export async function saveChoices(host: Host, project: string, held: StoredPolicy, inputs: { readonly [key: string]: string }): Promise<void> {
  if (shown === null) return;
  note = "";
  const policy = composed(held, shown, inputs);
  const raised = inputs.access === "full" && shown.access !== "full";
  const saved = raised
    ? await saveFullAccess(host, FULL_ACCESS_WARNING, project, policy, held.read_paths, held.hidden_paths, held.version)
    : await save(host, project, policy, held.read_paths, held.hidden_paths, held.version);
  if (saved.ok) return;
  const code = codeOf(saved.refusal);
  note = code === "sandbox_full_unavailable_windows"
    ? "Full access isn't available on Windows in this version."
    : code === "stale_revision"
    ? "Agent access changed since you opened it. The page now shows the saved access; make your change again."
    : `The access wasn't saved (${clean(code)}).`;
}
