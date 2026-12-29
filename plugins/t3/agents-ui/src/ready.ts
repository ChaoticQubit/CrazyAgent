import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import type { Agent } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";
import { list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts, pick, pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "./words.ts";

const SESSION_TASK = "Interactive session";
const RUNNING_MAX = 8;
const ACCOUNTS_PAGE = 32;
const NO_POOL = "model_rows_pool";
const NO_ACCOUNT = "model_pick_none";

const blocked = (sentence: string, ...fix: readonly Tree[]): Tree =>
  stack(text(sentence, "warning"), ...(fix.length === 0 ? [] : [row(...fix)]));
const refused = (code: string): string => words({ kind: "rejected", code });
const signIn = (): Tree =>
  blocked("Sign in to an account to start agents.", button("Open Accounts", "go:settings:accounts"));

let installed: readonly string[] = [];

/** Whether the project's pool gives any of the harnesses an account. Inputs: the host, the
 * harness ids and the project. Output: null when one gets an account or a read cannot say,
 * else the refusal codes. */
async function refusals(host: Host, harnesses: readonly string[], project: string): Promise<Set<string> | null> {
  const codes = new Set<string>();
  for (const harness of harnesses) {
    const picked = await pick(host, harness, null, project, "");
    if (picked.ok || !("code" in picked.refusal)) return null;
    if (picked.refusal.code !== NO_POOL && picked.refusal.code !== NO_ACCOUNT) return null;
    codes.add(picked.refusal.code);
  }
  return codes;
}

/** What to say when no installed harness gets an account. Inputs: the host, the project and
 * the refusal codes. Output: the sentence with its button, or null when a read fails. */
async function missing(host: Host, project: string, codes: ReadonlySet<string>): Promise<Tree | null> {
  const held = await accounts(host, null, ACCOUNTS_PAGE);
  if (!held.ok) return null;
  if (codes.has(NO_ACCOUNT)) {
    if (!held.value.items.some((account) => account.signed_in)) return signIn();
    return blocked(refused("agents_no_account"), button("Open Pools", "go:settings:pools"));
  }
  if (held.value.items.length === 0) return signIn();
  const made = await pools(host);
  if (!made.ok) return null;
  return blocked("No pool. Pick a pool to start.", made.value.pools.length === 0 || !actionable(project)
    ? button("Open Pools", "go:settings:pools")
    : button("Open project settings", `go:project:settings-pool:${project}`));
}

/** What stops the project's terminal from starting: a session that already runs stops nothing,
 * then the number of agents at work, a harness, an account and the project's pool. A read that
 * cannot answer stops nothing, so the terminal box says what the host refuses. Inputs: the
 * bound host, the project id and its running and stopped agents. Output: the sentence with at
 * most one button, or null when a terminal can start. */
export async function blocker(host: Host, project: string, agents: readonly Agent[]): Promise<Tree | null> {
  const working = agents.filter((agent) => agent.state === "running");
  if (working.some((agent) => agent.task === SESSION_TASK)) return null;
  if (working.length >= RUNNING_MAX) return blocked(refused("agents_running_full"));
  if (installed.length > 0 && await refusals(host, installed, project) === null) return null;
  const listed = await list(host);
  if (!listed.ok) return null;
  installed = listed.value.filter((harness) => harness.path !== null).map((harness) => harness.id);
  if (installed.length === 0) {
    return blocked("Install Claude Code or Codex to start agents.", button("Open Harnesses", "go:settings:harnesses"));
  }
  const codes = await refusals(host, installed, project);
  return codes === null ? null : missing(host, project, codes);
}
