import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { find, list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts, pick, pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "../../agents-ui/src/words.ts";

const HARNESS = "claude-code";
const ACCOUNTS_PAGE = 32;
const NO_POOL = "model_rows_pool";
const NO_ACCOUNT = "model_pick_none";

const SENTENCES: Readonly<Record<string, string>> = {
  exec_program_missing: "Claude Code wasn't found on this computer.",
  exec_program_replaceable:
    "Someone else who uses this computer could replace the program that was found, so CrazyAgent didn't start it. Install it again in its usual folder, or let only you and administrators change that folder, then try again.",
  exec_program_second_name:
    "The program that was found has a second name on this disk, and a change made under that name would change it too, so CrazyAgent didn't start it. If you installed it with pnpm, install it again with npm or its own installer. If it is Git, uninstall it, then right-click Git's installer and choose \"Run as administrator\". Then try again.",
  workflow_run_failed: "A step of this run failed.",
  workflow_graph_changed: "This build changed how that run works. Dismiss it and start again.",
  workflow_agent_refused: "The agent couldn't be started.",
  workflow_agent_lost: "The agent was lost when the app stopped.",
  workflow_agent_output_lost: "Part of what the agent wrote was lost, so its reply couldn't be used.",
  workflow_agent_output_too_long: "The agent wrote more on one line than can be read.",
  workflow_agent_ended_without_a_result: "The agent stopped before it replied.",
  workflow_agent_reported_an_error: "Claude Code reported an error instead of a reply.",
  workflow_reply_empty: "The agent sent back an empty reply.",
  workflow_reply_has_no_roadmap: "The agent's reply had no roadmap.",
  workflow_reply_has_no_release_process: "The agent's reply had no release process.",
  workflow_reply_has_no_tab: "The agent's reply had no Overview text.",
  workflow_reply_too_long: "The agent's reply was too long to keep.",
  workflow_research_kind_unknown: "This build doesn't know that kind of research.",
  workflow_role_unknown: "This build doesn't know that kind of agent.",
  overview_off: "Overview tabs are off in Project settings.",
  roadmap_status_off: "The roadmap is off in Project settings.",
};

type Section = "settings-pool" | "settings-access" | "settings-sandbox" | "settings-overview";
type Fix = "pool" | "pools" | "accounts" | "harnesses" | Exclude<Section, "settings-pool">;

const FIXES: Readonly<Record<string, Fix>> = {
  agents_project_no_pool: "pool",
  agents_no_account: "pools",
  agents_account_choice_refused: "pools",
  agents_sign_in_missing: "accounts",
  agents_sign_in_expired: "accounts",
  agents_account_key_missing: "accounts",
  agents_account_key_refused: "accounts",
  exec_program_missing: "harnesses",
  exec_program_replaceable: "harnesses",
  exec_program_second_name: "harnesses",
  agents_program_unreadable: "harnesses",
  agents_program_path_not_text: "harnesses",
  agent_access_unavailable: "settings-access",
  agent_policy_invalid: "settings-access",
  shared_folders_missing: "settings-sandbox",
  shared_folders_link: "settings-sandbox",
  shared_folders_too_many: "settings-sandbox",
  shared_folders_need_macos: "settings-sandbox",
  overview_off: "settings-overview",
  roadmap_status_off: "settings-overview",
};

const PAGES: Readonly<Record<"pools" | "accounts" | "harnesses", Tree>> = {
  pools: button("Open Pools", "go:settings:pools"),
  accounts: button("Open Accounts", "go:settings:accounts"),
  harnesses: button("Open Harnesses", "go:settings:harnesses"),
};

/** A run's reason in words. Input: the code. Output: its sentence, or a plain one that keeps
 * the code. */
export function sentence(code: string): string {
  return Object.hasOwn(SENTENCES, code) ? SENTENCES[code]! : words({ kind: "rejected", code });
}

const settings = (section: Section, project: string): Tree => button("Open project settings", `go:project:${section}:${project}`);

async function poolButton(host: Host, project: string): Promise<Tree> {
  const made = await pools(host);
  return made.ok && made.value.pools.length > 0 && actionable(project) ? settings("settings-pool", project) : PAGES.pools;
}

/** The button that opens where a run's reason is fixed. Inputs: the host, the project and the
 * code. Output: the button, or null when no page fixes it. */
export async function fix(host: Host, project: string, code: string): Promise<Tree | null> {
  const where = Object.hasOwn(FIXES, code) ? FIXES[code]! : null;
  if (where === null) return null;
  if (where === "pool") return poolButton(host, project);
  if (where === "pools" || where === "accounts" || where === "harnesses") return PAGES[where];
  return actionable(project) ? settings(where, project) : null;
}

const blocked = (said: string, opens: Tree): Tree => stack(text(said, "warning"), row(opens));
const signIn = (): Tree => blocked("Sign in to an account to start agents.", PAGES.accounts);

let lost: Tree | null = null;

/** The warning the last read left about a chosen Claude Code file that is gone while another
 * copy runs. Output: the warning, or nothing. */
export const lostNow = (): readonly Tree[] => (lost === null ? [] : [lost]);

/** What is already known to stop a run's agent from starting: no Claude Code, which every run
 * uses, no signed-in account or no pool for the project. A read that cannot answer stops
 * nothing. Inputs: the host and the project id. Output: the sentence with its button, or null
 * when a run can start. */
export async function blocker(host: Host, project: string): Promise<Tree | null> {
  lost = null;
  const listed = await list(host);
  const claude = listed.ok ? listed.value.find((harness) => harness.id === HARNESS) : undefined;
  if (listed.ok && (claude?.path ?? null) === null) {
    if (claude?.chosen !== true) return blocked("Install Claude Code to run research and planning.", PAGES.harnesses);
    const other = await find(host, HARNESS);
    if (other.ok && other.value.candidates.length === 0) return blocked("The Claude Code file you chose is gone.", PAGES.harnesses);
    if (other.ok) lost = blocked("The file you chose for Claude Code is gone, so agents run another copy.", PAGES.harnesses);
  }
  const picked = await pick(host, HARNESS, null, project, "");
  if (picked.ok || !("code" in picked.refusal)) return null;
  const { code } = picked.refusal;
  if (code !== NO_POOL && code !== NO_ACCOUNT) return null;
  const held = await accounts(host, null, ACCOUNTS_PAGE);
  if (!held.ok) return null;
  if (code === NO_ACCOUNT) {
    if (!held.value.items.some((account) => account.signed_in)) return signIn();
    return blocked(sentence("agents_no_account"), PAGES.pools);
  }
  if (held.value.items.length === 0) return signIn();
  return blocked("No pool. Pick a pool to start.", await poolButton(host, project));
}
