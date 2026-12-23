import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { HELPER, check, packetLines, tokenLines } from "./owner-packets.mjs";

const script = fileURLToPath(new URL("./owner-packets.mjs", import.meta.url));

/** A client packet built by hand, as every owner client built it before the helper. */
const HAND_BUILT = [
  "let mut packet = [0; 37];",
  'packet[..4].copy_from_slice(b"CAO1");',
  "packet[5..].copy_from_slice(&self.token);",
].join("\n");

/** The same packet from the helper, and a 4-byte length copy that is not a packet. */
const CLEAN = [
  'let packet = owner_packet(b"CAO1", client_tag(self.kind), &self.token);',
  "frame[..4].copy_from_slice(&(length as u32).to_be_bytes());",
  "fn known(&self, packet: &[u8; 37]) -> bool;",
  "let wide = [0_u8; 370];",
].join("\n");

/**
 * A throwaway git repository holding the given files, all tracked.
 * Input: a map of relative path to text. Output: the repository folder.
 */
function repository(files) {
  const root = mkdtempSync(path.join(tmpdir(), "owner-packets-"));
  execFileSync("git", ["init", "-q"], { cwd: root });
  for (const [name, text] of Object.entries(files)) {
    const file = path.join(root, name);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}

test("a hand-built packet fails in sources and integration tests, in every literal form", () => {
  const problems = check(
    new Map([
      ["crates/crazyagent/src/engine/owner/transport/watch.rs", HAND_BUILT],
      ["crates/crazyagent/tests/owner_client.rs", "let mut auth = [0u8;37];"],
      ["crates/crazyagent/src/ide/bridge.rs", "let mut packet = [0_u8; 37];"],
      [
        "crates/crazyagent/src/engine/owner/transport/ide.rs",
        "let mut packet = [0; secret_frame::OWNER_PACKET_BYTES];",
      ],
    ]),
  );
  assert.deepEqual(problems, [
    "crates/crazyagent/src/engine/owner/transport/watch.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
    "crates/crazyagent/tests/owner_client.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
    "crates/crazyagent/src/ide/bridge.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
    "crates/crazyagent/src/engine/owner/transport/ide.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
  ]);
});

test("the helper call, a 4-byte length copy and a packet parameter type pass", () => {
  assert.deepEqual(packetLines(CLEAN), []);
  assert.deepEqual(check(new Map([["crates/crazyagent/src/engine.rs", CLEAN]])), []);
});

/** One plain owner token per line, in every form the token rule names. */
const PLAIN_TOKENS = [
  "    token: [u8; 32],",
  "    spent: Option<[u8; 32]>,",
  "async fn connect_pinned(input: &Path, mut token: [u8; 32]) {}",
  "*current = Some(NativeAuthSlot { token: [0; 32] });",
  "let mut observed = [0; 32];",
  "let mut actual = [0_u8; 32];",
  "let mut token = [0u8; TOKEN_BYTES];",
].join("\n");

/** Same-shaped arrays that hold no owner token, and tokens held in the wiping alias. */
const NOT_TOKENS = [
  "    digest: [u8; 32],",
  "fn hash(file: &File, length: u64) -> Result<[u8; 32], EngineError> {}",
  "let mut bytes = [0; 32];",
  "fn watch(tokens: &[&[u8; 32]]) {}",
  "    token: OwnerToken,",
  "fn write_capability(path: &Path, token: &[u8; 32]) {}",
  "let mut token = owner_token();",
  "let mut token = [0; 320];",
].join("\n");

test("a plain owner token fails in every form the rule names", () => {
  assert.deepEqual(tokenLines(PLAIN_TOKENS), [1, 2, 3, 4, 5, 6, 7]);
  assert.deepEqual(check(new Map([["crates/crazyagent/tests/a.rs", "let mut token = [0; 32];"]])), [
    "crates/crazyagent/tests/a.rs:1: hold the owner token in bus_gateway::owner_client::packet::OwnerToken",
  ]);
});

test("digests, public ids, borrows and the wiping alias pass the token rule", () => {
  assert.deepEqual(tokenLines(NOT_TOKENS), []);
  assert.deepEqual(check(new Map([["crates/crazyagent/src/engine.rs", NOT_TOKENS]])), []);
});

test("the helper file itself may lay out the packet", () => {
  assert.deepEqual(check(new Map([[HELPER, HAND_BUILT]])), []);
});

test("a hand-built packet in the host's sources fails", () => {
  assert.deepEqual(check(new Map([["apps/host/src/owner_auth/hello.rs", HAND_BUILT]])), [
    "apps/host/src/owner_auth/hello.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
  ]);
});

test("a second packet layout under bus_gateway or the desktop shell fails", () => {
  const problems = check(
    new Map([
      ["crates/kernel/bus_gateway/src/owner_client/other.rs", HAND_BUILT],
      ["crates/kernel/bus_gateway/src/listener.rs", "let mut token = [0; 32];"],
      ["apps/desktop-shell/src/session.rs", HAND_BUILT],
    ]),
  );
  assert.deepEqual(problems, [
    "crates/kernel/bus_gateway/src/owner_client/other.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
    "crates/kernel/bus_gateway/src/listener.rs:1: hold the owner token in bus_gateway::owner_client::packet::OwnerToken",
    "apps/desktop-shell/src/session.rs:1: build the owner packet with bus_gateway::owner_client::packet::owner_packet",
  ]);
});

test("an owner token compared with == or != in the owner auth module fails", () => {
  const problems = check(
    new Map([
      ["apps/host/src/owner_auth.rs", "if slot.token == observed {"],
      ["crates/kernel/bus_gateway/src/owner_client/key_root.rs", "let same = *token != packet[5..];"],
    ]),
  );
  assert.deepEqual(problems, [
    "apps/host/src/owner_auth.rs:1: compare the owner token with subtle's ct_eq",
    "crates/kernel/bus_gateway/src/owner_client/key_root.rs:1: compare the owner token with subtle's ct_eq",
  ]);
});

test("an owner token compared with == in the bus gateway owner client fails", () => {
  const problems = check(
    new Map([
      ["crates/kernel/bus_gateway/src/owner_client/packet.rs", "if token == observed {"],
      ["crates/kernel/bus_gateway/src/owner_client.rs", "if token == observed {"],
    ]),
  );
  assert.deepEqual(problems, [
    "crates/kernel/bus_gateway/src/owner_client/packet.rs:1: compare the owner token with subtle's ct_eq",
    "crates/kernel/bus_gateway/src/owner_client.rs:1: compare the owner token with subtle's ct_eq",
  ]);
});

test("a ct_eq compare in the owner auth module and a token compare outside it pass", () => {
  const problems = check(
    new Map([
      ["apps/host/src/owner_auth.rs", "if !bool::from(slot.token.ct_eq(&**observed)) {"],
      ["apps/host/src/owner_auth/tests.rs", "assert_eq!(keys.authenticate(&root, &good, unchanged).unwrap(), owner(1));"],
      ["apps/host/src/sdk_fs.rs", "if token == other {"],
    ]),
  );
  assert.deepEqual(problems, []);
});

test("the script exits 1 on a tracked hand-built packet and 0 once it uses the helper", () => {
  const dirty = repository({ "crates/crazyagent/src/a.rs": `\n${HAND_BUILT}\n` });
  const clean = repository({ "crates/crazyagent/src/a.rs": CLEAN, [HELPER]: HAND_BUILT });
  try {
    assert.throws(
      () => execFileSync("node", [script, dirty], { encoding: "utf8", stdio: "pipe" }),
      (error) => error.status === 1 && error.stderr.includes("crates/crazyagent/src/a.rs:2:"),
    );
    const passed = execFileSync("node", [script, clean], { encoding: "utf8" });
    assert.match(passed, /every owner packet is built by the helper/);
  } finally {
    rmSync(dirty, { recursive: true, force: true });
    rmSync(clean, { recursive: true, force: true });
  }
});
