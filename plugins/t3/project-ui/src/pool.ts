import type { Host, Result } from "../../../../crates/sdk/ts/src/core.ts";
import { pools, savePool } from "../../../../crates/sdk/ts/src/generated/model.ts";
import { actionable, button, clean, el, heading, stack, text } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { Tree } from "../../../../crates/sdk/ts/src/page_kit.ts";
import { codeOf } from "./common.ts";

const NONE = ":none";

/** The Account pool section of a project's Settings. Inputs: the host and the project id.
 * Output: the section, naming the pool the project is in or saying that it has none. */
export async function poolSection(host: Host, project: string): Promise<Tree> {
  const listed = await pools(host);
  if (!listed.ok) {
    return stack(heading("Account pool"), el({ kind: "load_error", text: `Couldn't load your pools. (${clean(codeOf(listed.refusal))})` }), button("Try again", "retry"));
  }
  const offered = listed.value.pools.filter((pool) => actionable(pool.id));
  if (offered.length === 0) {
    return stack(
      heading("Account pool"),
      el({ kind: "empty", text: "No pools yet" }),
      text("Agents can't start without one.", "muted"),
      button("Open pools", "go:settings:pools"),
    );
  }
  const choices = [{ value: NONE, label: "No pool" }, ...offered.map((pool) => ({ value: pool.id, label: clean(pool.name) }))];
  const held = offered.find((pool) => pool.projects.includes(project));
  return stack(
    heading("Account pool"),
    ...(held === undefined ? [text("No pool. Agents in this project can't start until you pick one.", "muted")] : []),
    el({ kind: "select", id: "project-pool", label: "Pool", choices, selected: held === undefined ? 0 : offered.indexOf(held) + 1 }),
    button("Save pool", "save-pool", ["project-pool"]),
  );
}

/** Puts a project in one pool and takes it out of every other, leaving first so that it is never
 * in two. Inputs: the host, the project id and the pool id, or null for none. Output: the first
 * refusal, or the last success. */
export async function assignPool(host: Host, project: string, chosen: string | null): Promise<Result<unknown>> {
  const listed = await pools(host);
  if (!listed.ok) return listed;
  const left = listed.value.pools.filter((pool) => pool.id !== chosen && pool.projects.includes(project));
  const joined = listed.value.pools.filter((pool) => pool.id === chosen && !pool.projects.includes(project));
  let last: Result<unknown> = listed;
  for (const pool of left) {
    last = await savePool(host, { ...pool, projects: pool.projects.filter((each) => each !== project) });
    if (!last.ok) return last;
  }
  for (const pool of joined) {
    last = await savePool(host, { ...pool, projects: [...pool.projects, project] });
    if (!last.ok) return last;
  }
  return last;
}

/** Carries out Save pool. Inputs: the host, the project id and the named inputs. Output: the
 * note to show, empty once saved. */
export async function savePoolChoice(host: Host, project: string, inputs: { readonly [key: string]: string }): Promise<string> {
  const chosen = inputs["project-pool"];
  if (chosen === undefined) return "";
  const saved = await assignPool(host, project, chosen === NONE ? null : chosen);
  return saved.ok ? "" : `The pool wasn't saved (${clean(codeOf(saved.refusal))}). Try again.`;
}
