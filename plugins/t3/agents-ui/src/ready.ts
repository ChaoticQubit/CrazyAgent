import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { find, list } from "../../../../crates/sdk/ts/src/generated/harness.ts";
import { accounts, pick, pools } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, row, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { words } from "./words.ts";

const ACCOUNTS_PAGE = 32;
const NO_POOL = "model_rows_pool";
const NO_ACCOUNT = "model_pick_none";

const blocked = (sentence: string, ...fix: readonly Tree[]): Tree =>
  stack(text(sentence, "warning"), ...(fix.length === 0 ? [] : [row(...fix)]));
const refused = (code: string): string => words({ kind: "rejected", code });
const signIn = (): Tree =>
  blocked("Sign in to an account to start agents.", button("Open Accounts", "go:settings:accounts"));

let installed: readonly string[] = [];
let lost: readonly Tree[] = [];
const searched = new Map<string, boolean>();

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

/** The installed harnesses as the last read found them, empty before one. Output: the ids. */
export const installedNow = (): readonly string[] => installed;

/** What the last read found about chosen harness files that are gone while something can
 * still start. Output: the warnings, each with its button. */
export const lostNow = (): readonly Tree[] => lost;

/** Drops what the last read found, so the next one asks the host again. */
export function forget(): void {
  installed = [];
  lost = [];
  searched.clear();
}

const toHarnesses = (): Tree => button("Open Harnesses", "go:settings:harnesses");

/** Whether this computer holds another copy of a harness whose chosen file is gone, searched
 * for once while the list shows it gone. Inputs: the bound host and the harness id. Output:
 * the answer, or null when the search cannot say. */
async function otherCopy(host: Host, id: string): Promise<boolean | null> {
  const known = searched.get(id);
  if (known !== undefined) return known;
  const other = await find(host, id);
  if (!other.ok) return null;
  searched.set(id, other.value.candidates.length > 0);
  return other.value.candidates.length > 0;
}

/** Reads which harnesses can run. A chosen file that is gone leaves its harness usable while
 * this computer's search finds another copy, which is the one the host starts. Inputs: the
 * bound host. Output: null when the list cannot be read, else whether a search could not
 * say, and the sentences about gone files with no other copy. Sets the installed ids and the
 * warnings. */
async function readHarnesses(host: Host): Promise<{ readonly unknown: boolean; readonly gone: readonly string[] } | null> {
  const listed = await list(host);
  if (!listed.ok) return null;
  const usable: string[] = [];
  const warnings: Tree[] = [];
  const gone: string[] = [];
  let unknown = false;
  for (const harness of listed.value) {
    if (harness.path !== null || !harness.chosen) {
      searched.delete(harness.id);
      if (harness.path !== null) usable.push(harness.id);
      continue;
    }
    const other = await otherCopy(host, harness.id);
    if (other === null) unknown = true;
    else if (!other) gone.push(`The ${harness.name} file you chose is gone.`);
    else {
      usable.push(harness.id);
      warnings.push(blocked(`The file you chose for ${harness.name} is gone, so agents run another copy.`, toHarnesses()));
    }
  }
  installed = usable;
  lost = usable.length === 0 ? warnings : [...warnings, ...gone.map((sentence) => blocked(sentence, toHarnesses()))];
  return { unknown, gone };
}

/** What stops an agent or the project's terminal from starting: a harness, an account or the
 * project's pool. A read that cannot answer stops nothing, so the terminal box or the start
 * says what the host refuses. Inputs: the bound host and the project id. Output: the sentence
 * with its button, or null when one can start. */
export async function blocker(host: Host, project: string): Promise<Tree | null> {
  if (installed.length > 0 && lost.length === 0 && await refusals(host, installed, project) === null) return null;
  const read = await readHarnesses(host);
  if (read === null) return null;
  if (installed.length === 0) {
    if (read.unknown) return null;
    return blocked(read.gone[0] ?? "Install Claude Code or Codex to start agents.", toHarnesses());
  }
  const codes = await refusals(host, installed, project);
  return codes === null ? null : missing(host, project, codes);
}
