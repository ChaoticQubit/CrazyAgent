import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createConnection } from "node:net";

const WAIT_MS = 20_000;
/** What points git at another repository, index or store than the one of the folder it runs in. */
const ELSEWHERE = [
  "GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY",
  "GIT_ALTERNATE_OBJECT_DIRECTORIES", "GIT_NAMESPACE",
];
const OWN = "CRAZYAGENT_IDE_GIT_";
/** The most aliases of aliases that are followed. */
const ALIASES_MAX = 10;
const LOST = "The editor is not connected to CrazyAgent. Close the editor and open it again.";

/** A sentence that ends the command, as git would say it. */
export class Refused extends Error {}

/** The host's reply to a call that was refused by a code. */
export class Rejected extends Error {}

/** One call to the host, through the editor's own process. */
export type Ask = (name: string, args: object) => Promise<Record<string, unknown>>;

/** The way to the host and to git, for one command. */
export interface Desk {
  /** What the command is, and how many words stand before it. */
  kind: string;
  lead: number;
  ask: Ask;
  /** Runs git with the command's own input and output. Output: its exit code. */
  run(args: string[], more?: Record<string, string>): Promise<number>;
  /** Starts the editor's git anew, with what an alias stands for. Output: its exit code. */
  again(args: string[]): Promise<number>;
  /** What git prints, or nothing when it fails. Inputs: its words and an open file it reads. */
  told(args: string[], input?: string | number): string | undefined;
  /** Stops the git that runs. */
  stop(): void;
}

/** The way to the host and to git. Input: the environment, which gives up the secret. */
export function desk(env: Record<string, string | undefined>): Desk {
  const said = ["SOCKET", "SECRET", "REAL", "SELF", "KIND", "LEAD"].map((name) => env[`${OWN}${name}`]);
  const [socket, secret, git, self, kind, lead] = said;
  if (!socket || !secret || !git || !self || !kind || !lead) throw new Refused(LOST);
  const followed = Number(env[`${OWN}ALIASES`] ?? 0) + 1;
  const own = Object.entries(env).filter(([name]) => !name.startsWith(OWN) && !ELSEWHERE.includes(name));
  const kept = Object.fromEntries(own);
  let child: ChildProcess | undefined;
  const started = (program: string, args: string[], its: Record<string, string | undefined>): Promise<number> =>
    new Promise((done, fail) => {
      child = spawn(program, args, { env: its, stdio: "inherit" });
      child.on("error", fail);
      child.on("exit", (code, signal) => done(code ?? (signal === null ? 1 : 130)));
    });
  return {
    kind,
    lead: Number(lead),
    ask: async (name, args) => {
      const reply = await sent(socket, `${JSON.stringify({ secret, name, args })}\n`);
      if (reply.kind !== "ok") throw new Rejected(String(reply.code));
      const data = (reply.data ?? {}) as Record<string, unknown>;
      if (typeof data.refused === "string") throw new Refused(data.refused);
      return data;
    },
    run: (args, more = {}) => started(git, args, { ...kept, ...more }),
    again: async (args) => {
      if (!(followed <= ALIASES_MAX)) throw new Refused("The editor does not follow an alias that leads to so many others.");
      return started(self, args, { ...env, [`${OWN}ALIASES`]: String(followed) });
    },
    told: (args, input) => {
      const options = { env: kept, encoding: "utf8" as const, maxBuffer: 1 << 28 };
      const ran = typeof input === "number"
        ? spawnSync(git, args, { ...options, stdio: [input, "pipe", "inherit"] })
        : spawnSync(git, args, { ...options, input: input ?? "", stdio: ["pipe", "pipe", input === undefined ? "ignore" : "inherit"] });
      return ran.status === 0 ? ran.stdout : undefined;
    },
    stop: () => void child?.kill("SIGTERM"),
  };
}

function sent(socket: string, line: string): Promise<{ kind?: unknown; code?: unknown; data?: unknown }> {
  return new Promise((resolve, reject) => {
    let held = "";
    const connection = createConnection(socket, () => connection.write(line));
    const fail = (): void => {
      connection.destroy();
      reject(new Refused(LOST));
    };
    connection.setEncoding("utf8");
    connection.setTimeout(WAIT_MS, fail);
    connection.on("error", fail);
    connection.on("data", (text: string) => (held += text));
    connection.on("close", () => {
      try {
        resolve(JSON.parse(held) as object);
      } catch {
        fail();
      }
    });
  });
}

/** Waits until a job of the host is done. Output: what it left. */
export async function waited(desk: Desk, job: unknown): Promise<Record<string, unknown>> {
  for (;;) {
    const told = await desk.ask("git_wait", { job });
    if (told.done !== true) continue;
    const left = (told.left ?? {}) as Record<string, unknown>;
    if (typeof left.refused === "string") throw new Refused(left.refused);
    return left;
  }
}
