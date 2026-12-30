import { copyFileSync, readFileSync, rmSync, statSync, utimesSync } from "node:fs";
import { dirname, isAbsolute, resolve } from "node:path";
import { Refused, waited, type Desk } from "./git-run.js";

const KEEP_MS = 5000;
const GONE = "ide_git_hold_gone";

/** The bytes of a file, none when there is none. */
function bytes(file: string): Buffer | undefined {
  try {
    return readFileSync(file);
  } catch {
    return undefined;
  }
}

/**
 * Runs one git command that may change what is staged. The editor may not write the project's
 * own index, so git works on a copy while the host holds the real one, and the host then takes
 * over what differs. Inputs: the way to the host and to git, the words before the verb, all words
 * and the clean-up to run when the command is stopped. Output: git's exit code.
 */
export async function staged(desk: Desk, lead: string[], args: string[], stopped: (() => void)[]): Promise<number> {
  const top = desk.told([...lead, "rev-parse", "--show-toplevel"])?.trimEnd();
  if (!top) return desk.run(args);
  const own = desk.told([...lead, "rev-parse", "--git-path", "index"])?.trimEnd() ?? "";
  const begun = await desk.ask("git_begin", { folder: top });
  const { hold, index } = begun;
  let gone = false;
  const drop = async (): Promise<void> => void await desk.ask("git_drop", { hold }).catch(() => undefined);
  if (typeof index !== "string" || !isAbsolute(index)) {
    await drop();
    throw new Refused("CrazyAgent did not say where to stage, so nothing was run. Try again.");
  }
  stopped.push(() => void drop());
  const keeping = setInterval(() => {
    desk.ask("git_keep", { hold }).catch((error: unknown) => {
      if (!(error instanceof Error) || error.message !== GONE) return;
      gone = true;
      desk.stop();
    });
  }, KEEP_MS);
  try {
    const before = copied(resolve(folderOf(lead), own), index);
    const code = await desk.run(args, { GIT_INDEX_FILE: index });
    if (gone) throw new Refused("CrazyAgent stopped waiting for this command. What it staged was not kept; look at the changes and try again.");
    const after = bytes(index);
    if (after === undefined || before?.equals(after)) {
      await drop();
      return code;
    }
    await carried(desk, hold);
    return code;
  } finally {
    clearInterval(keeping);
    rmSync(dirname(index), { recursive: true, force: true });
  }
}

/** The folder git runs in, given the words before its verb. */
function folderOf(lead: string[]): string {
  let folder = process.cwd();
  lead.forEach((word, at) => {
    if (word === "-C") folder = resolve(folder, lead[at + 1] ?? ".");
  });
  return folder;
}

/** Copies the project's index with its time, which tells git which files may have changed since.
 * Output: its bytes, none when the project has no index yet. */
function copied(own: string, index: string): Buffer | undefined {
  if (bytes(own) === undefined) return undefined;
  const { mtimeMs } = statSync(own);
  copyFileSync(own, index);
  const at = Math.floor(mtimeMs) / 1000;
  utimesSync(index, at, at);
  return bytes(index);
}

async function carried(desk: Desk, hold: unknown): Promise<void> {
  try {
    const { job } = await desk.ask("git_end", { hold });
    await waited(desk, job);
  } catch (error) {
    const why = error instanceof Refused ? error.message : "CrazyAgent did not answer.";
    throw new Refused(`git ran, but what it staged could not be put into the project: ${why}`);
  }
}
