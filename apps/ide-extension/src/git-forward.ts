import { staged } from "./git-index.js";
import { reached } from "./git-remote.js";
import { Refused, desk, type Desk } from "./git-run.js";

const OWN_TERMINAL = "Use your own terminal.";

/** Runs one command of the editor's git, which the program that started this has told apart: a
 * remote one, one that stays on this machine, or neither. Inputs: its words, the way to the host
 * and to git, and the clean-ups to run when it is stopped. Output: the exit code. */
async function forwarded(args: string[], at: Desk, stopped: (() => void)[]): Promise<number> {
  const [lead, name = "", rest] = [args.slice(0, at.lead), args[at.lead], args.slice(at.lead + 1)];
  if (at.kind === "remote") return reached(at, lead, args, stopped);
  if (at.kind !== "local") return at.again([...lead, ...meant(at, lead, name), ...rest]);
  if (name === "add" && rest.some((word) => word === "-N" || word === "--intent-to-add")) {
    throw new Refused("The editor cannot mark a new file without staging it. Stage the file instead.");
  }
  return staged(at, lead, args, stopped);
}

/** The words an alias stands for. They are run in its place, so that they are told apart like any
 * others. Inputs: the way to git, the words before the alias and the alias. */
function meant(at: Desk, lead: string[], name: string): string[] {
  const set = (key: string): string | undefined => at.told([...lead, "config", "--get", key])?.replace(/\n$/, "");
  const value = set(`alias.${name}`) ?? set(`alias.${name}.command`);
  if (value === undefined) throw new Refused(`The editor does not run git ${name}. ${OWN_TERMINAL}`);
  if (value.startsWith("!")) throw new Refused(`The editor does not run git ${name}, an alias that starts a program. ${OWN_TERMINAL}`);
  const words = split(value);
  if (words.length === 0) throw new Refused(`The editor cannot read what the alias ${name} stands for. ${OWN_TERMINAL}`);
  return words;
}

/** Splits an alias as git does, at spaces outside quotes. Output: its words, none for a quote or
 * a backslash that is left open. */
function split(text: string): string[] {
  const words: string[] = [];
  let [word, quote]: [string | undefined, string] = [undefined, ""];
  for (let at = 0; at < text.length; at += 1) {
    const mark = text[at] as string;
    if (quote === "" && /\s/.test(mark)) {
      if (word !== undefined) words.push(word);
      word = undefined;
      continue;
    }
    word ??= "";
    if (mark === quote) quote = "";
    else if (quote === "" && (mark === '"' || mark === "'")) quote = mark;
    else if (mark !== "\\" || quote === "'") word += mark;
    else if (at + 1 === text.length) return [];
    else word += text[(at += 1)];
  }
  if (word !== undefined) words.push(word);
  return quote === "" ? words : [];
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
