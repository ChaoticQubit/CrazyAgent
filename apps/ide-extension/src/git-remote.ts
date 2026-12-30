import { closeSync, openSync, readFileSync, readSync, readdirSync, rmSync } from "node:fs";
import { isAbsolute, join } from "node:path";
import { staged } from "./git-index.js";
import { Refused, waited, type Desk } from "./git-run.js";

const HAVE_MAX = 1000;
/** The one setting the editor puts before a verb that may be left out here. */
const HARMLESS = "user.useConfigOnly=true";
const REBASE = "Your branch and the remote one both have new commits, and the editor cannot rebase. Use your own terminal.";
const NOWHERE = "CrazyAgent did not say where it left what came from the remote, so nothing was taken over. Try again.";

/**
 * Runs `fetch`, `pull` or `push`. The host reaches the remote; git here takes over what came
 * and, for a pull, merges it. Inputs: as for a command that stages. Output: the exit code.
 */
export async function reached(desk: Desk, lead: string[], args: string[], stopped: (() => void)[]): Promise<number> {
  lead.forEach((word, at) => {
    const plain = word === "-C" || lead[at - 1] === "-C" || word === HARMLESS || (word === "-c" && lead[at + 1] === HARMLESS);
    if (!plain) throw new Refused(`The editor does not run git with \`${word}\` here. Use your own terminal.`);
  });
  const at = lead.filter((word, index) => word === "-C" || lead[index - 1] === "-C");
  const words = args.slice(lead.length);
  const pull = words[0] === "pull" ? pulled(desk, at, words) : undefined;
  const folder = desk.told([...at, "rev-parse", "--show-toplevel"])?.trimEnd();
  if (!folder) throw new Refused("The editor cannot use git in this folder. Use your own terminal.");
  const listed = desk.told([...at, "for-each-ref", "--sort=-creatordate", `--count=${HAVE_MAX}`, "--format=%(objectname)"]);
  const have = [...new Set((listed ?? "").split("\n").filter(Boolean))];
  const { job } = await desk.ask("git_run", { args: pull?.words ?? words, folder, have });
  stopped.push(() => void desk.ask("git_stop", { job }).catch(() => undefined));
  const left = await waited(desk, job);
  const { folder: came } = left;
  if (typeof came !== "string" || !isAbsolute(came)) throw new Refused(NOWHERE);
  try {
    if (typeof left.said === "string" && left.said !== "") process.stderr.write(`${left.said}\n`);
    taken(desk, at, came, words.includes("--prune") || words.includes("-p"));
  } finally {
    rmSync(came, { recursive: true, force: true });
  }
  const code = Number(left.code);
  if (code !== 0 || pull === undefined) return code;
  if (!pull.rebase) return staged(desk, at, [...at, "merge", "--no-edit", ...pull.merge, "@{upstream}"], stopped);
  const apart = desk.told([...at, "merge-base", "--is-ancestor", "HEAD", "@{upstream}"]) === undefined;
  if (apart && desk.told([...at, "merge-base", "--is-ancestor", "@{upstream}", "HEAD"]) === undefined) throw new Refused(REBASE);
  return apart ? 0 : staged(desk, at, [...at, "merge", "--ff-only", ...pull.merge, "@{upstream}"], stopped);
}

/** Splits a pull into what the host fetches and how git here merges it, by the command's options
 * and, without one, by the owner's and the project's settings. */
function pulled(desk: Desk, at: string[], words: string[]): { words: string[]; merge: string[]; rebase: boolean } {
  const said = (...options: string[]): boolean => options.some((option) => words.includes(option));
  const set = (name: string): string => desk.told([...at, "config", "--get", name])?.trim() ?? "";
  const branch = desk.told([...at, "symbolic-ref", "--short", "-q", "HEAD"])?.trim() ?? "";
  const wanted = set(`branch.${branch}.rebase`) || set("pull.rebase");
  const own = new Set(["-r", "--rebase", "--no-rebase", "--ff-only", "--ff", "--autostash"]);
  const merge = said("--autostash") ? ["--autostash"] : [];
  if (said("--ff-only") || (!said("--ff", "--no-rebase") && set("pull.ff") === "only")) merge.push("--ff-only");
  return {
    words: words.filter((word) => !own.has(word)),
    merge,
    rebase: said("-r", "--rebase") || (!said("--no-rebase") && wanted !== "" && wanted !== "false"),
  };
}

/** Takes over what the host left: the packs, then the refs. A tag the project has stays as it
 * is, and a remote branch that is gone goes only when that was asked for. */
function taken(desk: Desk, at: string[], folder: string, prune: boolean): void {
  const names = readdirSync(folder);
  for (const name of names.filter((name) => /^pack-\d+$/.test(name))) {
    const file = openSync(join(folder, name), "r");
    try {
      if (empty(file)) continue;
      if (desk.told([...at, "index-pack", "--stdin"], file) === undefined) throw new Refused("what came from the remote could not be stored");
    } finally {
      closeSync(file);
    }
  }
  if (!names.includes("refs")) return;
  const lines = readFileSync(join(folder, "refs"), "utf8").split("\n").filter(Boolean).map((line) => line.split(" "));
  const known = new Map((desk.told([...at, "for-each-ref", "--format=%(refname) %(objectname)"]) ?? "")
    .split("\n").filter(Boolean).map((line) => line.split(" ") as [string, string]));
  const there = new Set(lines.map(([, name]) => name));
  const whole = lines.filter(([id]) => id === "all").map(([, start]) => start as string);
  const lost = [...known.keys()].filter((name) =>
    whole.some((start) => name.startsWith(start) && name !== `${start}HEAD`) && !there.has(name));
  if (prune && lost.length > 0) changed(desk, at, lost.map((name) => `delete ${name}`));
  const news = lines.filter(([id, name]) => id !== "all" && known.get(name as string) !== id);
  const fresh = news.filter(([, name]) => !name?.startsWith("refs/tags/") || !known.has(name));
  if (fresh.length > 0) changed(desk, at, fresh.map(([id, name]) => `update ${name} ${id}`));
}

/** Whether a pack holds no object, which git does not store. */
function empty(file: number): boolean {
  const head = Buffer.alloc(12);
  return readSync(file, head, 0, 12, 0) < 12 || head.readUInt32BE(8) === 0;
}

function changed(desk: Desk, at: string[], lines: string[]): void {
  const done = desk.told([...at, "update-ref", "--no-deref", "-m", "editor", "--stdin"], `${lines.join("\n")}\n`);
  if (done === undefined) throw new Refused("the branches of the remote could not be updated");
}
