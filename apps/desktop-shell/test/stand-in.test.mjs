import assert from "node:assert/strict";
import { test } from "node:test";
import { assertExpected, open, parted, refused } from "./live/stand-in.mjs";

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
  assert.deepEqual(refused(lines, new Set([12, 13])), ["codex remote:*:443", "claude /private/var/run/mDNSResponder"]);
});

test("a refused name lookup is named by its program and every other refusal stays", () => {
  const refusals = ["codex /private/var/run/mDNSResponder", "codex /private/var/run/mDNSResponder", "claude remote:*:443"];
  assert.deepEqual(parted(refusals), { lookups: ["codex"], others: ["claude remote:*:443"] });
});

test("a request no harness makes of its model fails the run", () => {
  assertExpected([{ asked: "POST /v1/messages?beta=true" }, { asked: "GET /v1/models" }, { asked: "POST /v1/responses" }]);
  assert.throws(() => assertExpected([{ asked: "POST /api/event_logging" }]));
});
