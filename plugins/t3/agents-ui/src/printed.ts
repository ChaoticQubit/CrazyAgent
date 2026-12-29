import type { Host, Result, Wire } from "../../../../crates/sdk/ts/src/core.ts";
import { call, decodeU64, encodeU64 } from "../../../../crates/sdk/ts/src/core.ts";
import { OUTPUT } from "../../../../crates/sdk/ts/src/generated/agent_desk.ts";

const ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const LOST = String.fromCharCode(0xfffd);

/** What a run printed since a place in it: the bytes, the next place, whether the run ended and
 * how many bytes were dropped before them. */
export type Printed = {
  readonly bytes: readonly number[]; readonly next: bigint; readonly ended: boolean; readonly dropped: bigint;
};

/** The bytes of base64 text, as plain numbers, because the terminal app's engine has no byte
 * arrays. Input: the text. Output: the bytes. Throws `sdk_wire_bytes` for any other text. */
function bytes(value: Wire | undefined): number[] {
  if (typeof value !== "string" || value.length % 4 !== 0 || !/^[A-Za-z0-9+/]*={0,2}$/u.test(value)) {
    throw new TypeError("sdk_wire_bytes");
  }
  const out: number[] = [];
  let held = 0;
  let bits = 0;
  for (const char of value.replace(/=+$/u, "")) {
    held = ((held << 6) | ALPHABET.indexOf(char)) & 0xffff;
    bits += 6;
    if (bits < 8) continue;
    bits -= 8;
    out.push((held >> bits) & 255);
  }
  return out;
}

/** The text of UTF-8 bytes, and the bytes at its end that begin a character still to come. A
 * byte that belongs to no character is drawn as the replacement mark. Input: the bytes. */
export function utf8(from: readonly number[]): { readonly text: string; readonly rest: readonly number[] } {
  const parts: string[] = [];
  let at = 0;
  while (at < from.length) {
    const lead = from[at]!;
    const size = lead < 0x80 ? 1 : lead >= 0xc2 && lead < 0xe0 ? 2 : lead >= 0xe0 && lead < 0xf0 ? 3 : lead >= 0xf0 && lead < 0xf5 ? 4 : 0;
    const tail = from.slice(at + 1, at + size);
    const stray = tail.findIndex((byte) => (byte & 0xc0) !== 0x80);
    if (size > 1 && stray === -1 && at + size > from.length) return { text: parts.join(""), rest: from.slice(at) };
    const point = size < 2 ? lead : tail.reduce((held, byte) => (held << 6) | (byte & 0x3f), lead & (0x7f >> size));
    const least = [0, 0, 0x80, 0x800, 0x10000][size]!;
    const whole = size > 0 && stray === -1 && point >= least && point <= 0x10ffff && (point < 0xd800 || point > 0xdfff);
    parts.push(whole ? String.fromCodePoint(point) : LOST);
    at += whole ? size : 1;
  }
  return { text: parts.join(""), rest: [] };
}

/** Reads what a run printed from a place in it. Inputs: the host, the agent id and the place.
 * Output: what it printed, or the refusal. */
export function printed(host: Host, id: string, from: bigint): Promise<Result<Printed>> {
  return call(host, OUTPUT, { id, from: encodeU64(from) }, (value) => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) throw new TypeError("sdk_wire_agent_output");
    const { data, next, ended, dropped } = value as { readonly [key: string]: Wire };
    return { bytes: bytes(data), next: decodeU64(next!), ended: ended === true, dropped: decodeU64(dropped!) };
  });
}
