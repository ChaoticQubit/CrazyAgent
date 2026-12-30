import { randomBytes, timingSafeEqual } from "node:crypto";
import { rmSync } from "node:fs";
import { createServer, type Socket } from "node:net";
import { dirname, join } from "node:path";
import type { Call } from "./session.js";

/** The calls a git command may have carried to the host, and the longest of them. */
const NAMES = new Set(["git_begin", "git_keep", "git_drop", "git_end", "git_run", "git_wait", "git_stop"]);
const LINE_BYTES_MAX = 60 * 1024;
const WAIT_MS = 15_000;
const VARIABLES = ["SOCKET", "NODE", "FORWARD", "SECRET"] as const;

/**
 * Carries the calls of the editor's git to the host, so that the session stays in this process.
 * It tells the programs this process starts where to call, and with which secret. Inputs: the
 * call to the host and the environment. Output: what to dispose of; nothing in an editor with
 * Full access, whose git runs as it is.
 */
export function gitRelay(call: Call | undefined, env: Record<string, string | undefined>): { dispose(): void }[] {
  const beside = env.CRAZYAGENT_IDE_SOCKET;
  if (!call || !beside || env.CRAZYAGENT_IDE_ACCESS === "full") return [];
  const secret = randomBytes(32).toString("hex");
  const place = join(dirname(beside), `g${randomBytes(4).toString("hex")}`);
  const values = [place, process.execPath, join(__dirname, "git-forward.js"), secret];
  const named = (at: number): string => `CRAZYAGENT_IDE_GIT_${VARIABLES[at]}`;
  const forget = (): void => VARIABLES.forEach((_, at) => delete env[named(at)]);
  const server = createServer((connection) => serve(connection, secret, call));
  server.on("error", forget);
  server.listen(place);
  values.forEach((value, at) => (env[named(at)] = value));
  return [{
    dispose: () => {
      forget();
      server.close();
      rmSync(place, { force: true });
    },
  }];
}

function serve(connection: Socket, secret: string, call: Call): void {
  let held = "";
  connection.setEncoding("utf8");
  connection.setTimeout(WAIT_MS * 2, () => connection.destroy());
  connection.on("error", () => connection.destroy());
  connection.on("data", (text: string) => {
    held += text;
    if (Buffer.byteLength(held) > LINE_BYTES_MAX) return void connection.destroy();
    if (!held.endsWith("\n")) return;
    const line = held;
    held = "";
    void answer(line, secret, call).then((reply) => {
      if (reply === undefined) connection.destroy();
      else connection.end(`${JSON.stringify(reply)}\n`);
    });
  });
}

/** Carries one line on. Output: the reply, or nothing for a line without the secret. */
async function answer(line: string, secret: string, call: Call): Promise<object | undefined> {
  let asked: { secret?: unknown; name?: unknown; args?: unknown };
  try {
    asked = JSON.parse(line) as typeof asked;
  } catch {
    return undefined;
  }
  const { name, args } = asked;
  if (typeof asked.secret !== "string" || !same(asked.secret, secret)) return undefined;
  if (typeof name !== "string" || !NAMES.has(name) || typeof args !== "object" || args === null) return undefined;
  try {
    return await call(`ide.${name}`, args);
  } catch (error) {
    return { kind: "rejected", code: error instanceof Error ? error.message : "host_unanswered" };
  }
}

function same(one: string, other: string): boolean {
  const [left, right] = [Buffer.from(one), Buffer.from(other)];
  return left.length === right.length && timingSafeEqual(left, right);
}
