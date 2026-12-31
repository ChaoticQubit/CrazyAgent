import assert from "node:assert/strict";
import { test } from "node:test";
import { assertExpected, open, parted, refused, sighted } from "./live/stand-in.mjs";

const SOCKET = '(allow network-outbound (remote unix-socket (path-literal "/private/tmp/ask.sock")))';
const outbound = (target) => `(allow network-outbound (remote ip "${target}"))`;
const LOOKUP = '(allow network-outbound (literal "/private/var/run/mDNSResponder"))';

test("a profile that reaches the stand-in, a key relay and its sockets is sealed", () => {
  assert.deepEqual(open([SOCKET, outbound("localhost:50000"), outbound("localhost:41430")].join("\n"), 50_000), []);
});

test("a proxy's port, any host and the name lookup each leave a profile open", () => {
  const rules = [outbound("localhost:41300"), outbound("*:*"), outbound("*:443"), LOOKUP, "(allow network*)"];
  assert.deepEqual(open(rules.join("\n"), 50_000), rules);
});

test("a refused connection counts for the run's processes alone, repeats included", () => {
  const lines = [
    "E kernel[0:1] (Sandbox) Sandbox: codex(12) deny(1) network-outbound remote:*:443",
    "E kernel[0:1] 3 duplicate reports for Sandbox: claude(13) deny(1) network-outbound /private/var/run/mDNSResponder",
    "E kernel[0:1] (Sandbox) Sandbox: codex(99) deny(1) network-outbound remote:*:443",
    "E kernel[0:1] (Sandbox) Sandbox: codex(12) deny(1) mach-lookup com.apple.diagnosticd",
  ];
  assert.deepEqual(refused(lines, sighted(sighted(new Map(), [12, 13], 0), [12, 13], 500)), ["codex remote:*:443", "claude /private/var/run/mDNSResponder"]);
});

test("a refused connection counts only while its number was a process of the run", () => {
  const at = (time, pid) => `2026-12-31 02:${time} E kernel[0:1] (Sandbox) Sandbox: curl(${pid}) deny(1) network-outbound remote:*:${pid}`;
  const when = (time) => new Date(`2026-12-31T02:${time}`).getTime();
  const seen = new Map();
  for (const time of ["20:00.000", "20:00.100", "20:00.200", "35:00.000"]) sighted(seen, [12], when(time));
  const told = (time) => refused([at(time, 12)], seen).length;
  assert.deepEqual(["19:50.000", "20:00.150", "20:05.000", "28:00.000", "35:01.000", "41:00.000"].map(told), [0, 1, 1, 0, 1, 0]);
  assert.deepEqual(refused([at("20:00.150", 13)], seen), []);
});

test("a refused name lookup is named by its program and every other refusal stays", () => {
  const refusals = ["codex /private/var/run/mDNSResponder", "codex /private/var/run/mDNSResponder", "claude remote:*:443"];
  assert.deepEqual(parted(refusals), { lookups: ["codex"], others: ["claude remote:*:443"] });
});

test("a request no harness makes of its model fails the run", () => {
  assertExpected([{ asked: "POST /v1/messages?beta=true" }, { asked: "GET /v1/models" }, { asked: "POST /v1/responses" }]);
  assert.throws(() => assertExpected([{ asked: "POST /api/event_logging" }]));
});
