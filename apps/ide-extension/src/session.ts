import { readFileSync } from "node:fs";
import { exchange, type Reply } from "./wire.js";

const SOCKET = "CRAZYAGENT_IDE_SOCKET";
const KEY_FILE = "CRAZYAGENT_IDE_CAPABILITY_FILE";
const KEPT = "crazyagent.session";
const TOKEN = /^[0-9a-f]{64}$/;
const ENDED = new Set(["ide_capability_refused", "ide_session_taken"]);

/** Where the session outlives a window reload: the editor's secret storage. */
export interface Secrets {
  get(name: string): PromiseLike<string | undefined>;
  store(name: string, value: string): PromiseLike<void>;
}

/** One call to the host under this window's session. */
export type Call = (name: string, args: object) => Promise<Reply>;

/**
 * Takes this window's way to the host. The one-time key is read before this returns and traded
 * for a session at once; with no key file the session kept from before a reload is used, once the
 * terminals of the window before, which nothing shows any more, are ended.
 * Inputs: the editor's environment, its secret storage and what to run, once, when the host
 * will not serve this window. Output: the call, or nothing in an editor CrazyAgent did not
 * start. A call rejects with `host_closed` when there is no session.
 */
export function connectHost(
  env: Record<string, string | undefined>,
  secrets: Secrets,
  lost: () => void,
): Call | undefined {
  const socket = env[SOCKET];
  if (!socket) return undefined;
  let told = false;
  const tell = (): void => {
    if (told) return;
    told = true;
    lost();
  };
  const key = keyIn(env[KEY_FILE]);
  const session = key === undefined ? resumed(socket, secrets) : trade(socket, key, secrets);
  void session.then((held) => {
    if (held === undefined) tell();
  });
  return async (name, args) => {
    const held = await session;
    if (held === undefined) throw new Error("host_closed");
    const reply = await exchange(socket, held, name, args);
    if (reply.kind === "rejected" && ENDED.has(reply.code)) tell();
    return reply;
  };
}

function token(text: unknown): Buffer | undefined {
  return typeof text === "string" && TOKEN.test(text) ? Buffer.from(text, "hex") : undefined;
}

function keyIn(file: string | undefined): Buffer | undefined {
  try {
    return file ? token(readFileSync(file, "utf8")) : undefined;
  } catch {
    return undefined;
  }
}

async function resumed(socket: string, secrets: Secrets): Promise<Buffer | undefined> {
  const held = await kept(secrets);
  if (held !== undefined) await exchange(socket, held, "ide.terminal_close_all", {}).catch(() => undefined);
  return held;
}

async function kept(secrets: Secrets): Promise<Buffer | undefined> {
  try {
    return token(await secrets.get(KEPT));
  } catch {
    return undefined;
  }
}

async function trade(socket: string, key: Buffer, secrets: Secrets): Promise<Buffer | undefined> {
  try {
    const reply = await exchange(socket, key, "ide.session", {});
    if (reply.kind !== "ok") return undefined;
    const session = token((reply.data as { token?: unknown } | null)?.token);
    if (session !== undefined) {
      await Promise.resolve(secrets.store(KEPT, session.toString("hex"))).catch(() => undefined);
    }
    return session;
  } catch {
    return undefined;
  }
}
