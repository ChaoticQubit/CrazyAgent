import { staged } from "./git-index.js";
import { reached } from "./git-remote.js";
import { Refused, desk, type Desk } from "./git-run.js";

/** The words before a verb that take the next word with them. */
const TWO = new Set(["-c", "-C", "--git-dir", "--work-tree", "--namespace", "--config-env"]);
const REMOTE = new Set(["fetch", "pull", "push"]);
const NEVER = new Set(["ls-remote", "clone", "submodule", "remote-https", "remote-ssh", "remote-ext", "daemon", "send-pack", "fetch-pack"]);

/** Runs one command of the editor's git. Inputs: its words, the way to the host and to git, and
 * the clean-ups to run when it is stopped. Output: the exit code. */
async function forwarded(args: string[], at: Desk, stopped: (() => void)[]): Promise<number> {
  let verb = 0;
  while (verb < args.length && args[verb]?.startsWith("-")) verb += TWO.has(args[verb] as string) ? 2 : 1;
  const [lead, name = "", rest] = [args.slice(0, verb), args[verb], args.slice(verb + 1)];
  if (NEVER.has(name)) throw new Refused(`The editor does not run git ${name}. Use your own terminal.`);
  if (REMOTE.has(name)) return reached(at, lead, args, stopped);
  if (name === "add" && rest.some((word) => word === "-N" || word === "--intent-to-add")) {
    throw new Refused("The editor cannot mark a new file without staging it. Stage the file instead.");
  }
  return staged(at, lead, args, stopped);
}

async function main(): Promise<number> {
  const stopped: (() => void)[] = [];
  try {
    const at = desk(process.env);
    for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"] as const) {
      process.once(signal, () => {
        at.stop();
        for (const run of stopped) run();
        setTimeout(() => process.exit(130), 500);
      });
    }
    return await forwarded(process.argv.slice(2), at, stopped);
  } catch (error) {
    const said = error instanceof Refused ? error.message : "CrazyAgent did not answer this command. Look at the project before you run it again.";
    process.stderr.write(`fatal: ${said}\n`);
    return 128;
  }
}

void main().then((code) => (process.exitCode = code));
