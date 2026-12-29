import { createConnection } from "node:net";

const HELLO = Buffer.from("CAI1\0", "latin1");
const FRAME_BYTES_MAX = 64 * 1024;
const WAIT_MS = 15_000;

/** What the host answers one call with. */
export type Reply = { kind: "ok"; data: unknown } | { kind: "rejected"; code: string };

/**
 * One call over one connection. Inputs: the socket, the 32 byte token, the call's name and
 * arguments. Output: the host's reply. It rejects with `host_unreachable` when nothing was
 * sent and `host_unanswered` when the call went out and no readable reply came back.
 */
export function exchange(socket: string, token: Buffer, name: string, args: object): Promise<Reply> {
  return new Promise((resolve, reject) => {
    const body = Buffer.from(JSON.stringify({ name, args }), "utf8");
    const length = Buffer.alloc(4);
    length.writeUInt32BE(body.length);
    let sent = false;
    let held = Buffer.alloc(0);
    const connection = createConnection(socket);
    const fail = (): void => {
      connection.destroy();
      reject(new Error(sent ? "host_unanswered" : "host_unreachable"));
    };
    connection.setTimeout(WAIT_MS, fail);
    connection.on("error", fail);
    connection.on("close", fail);
    connection.on("connect", () => {
      sent = true;
      connection.write(Buffer.concat([HELLO, token, length, body]));
    });
    connection.on("data", (chunk: Buffer) => {
      held = Buffer.concat([held, chunk]);
      if (held.length < 4) return;
      const size = held.readUInt32BE(0);
      if (size > FRAME_BYTES_MAX) return fail();
      if (held.length < 4 + size) return;
      const reply = readReply(held.subarray(4, 4 + size));
      if (reply === undefined) return fail();
      resolve(reply);
      connection.destroy();
    });
  });
}

function readReply(body: Buffer): Reply | undefined {
  try {
    const reply = JSON.parse(body.toString("utf8")) as Partial<{ kind: string; code: unknown; data: unknown }>;
    if (reply.kind === "ok") return { kind: "ok", data: reply.data };
    if (reply.kind === "rejected" && typeof reply.code === "string") return { kind: "rejected", code: reply.code };
  } catch {
    return undefined;
  }
  return undefined;
}
