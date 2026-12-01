import "./load-source.mjs";
import assert from "node:assert/strict";
import test from "node:test";

const { refusalOf, refusalEvent } = await import("../src/plugins/refusal.ts");

test("a security error thrown at once and a refusal error event read as the same refusal", () => {
  assert.equal(refusalOf(new DOMException("The operation is insecure.", "SecurityError")),
    "security");
  assert.equal(refusalOf(refusalEvent("websocket")), "security");
  assert.equal(refusalOf(refusalEvent("nested worker")), "security");
});

test("a failed fetch reads as network and a refused string as eval", () => {
  assert.equal(refusalOf(new TypeError("Load failed")), "network");
  assert.equal(refusalOf(new EvalError("Refused to evaluate")), "eval");
});

test("any other error or thrown value reads as other, never as a refusal", () => {
  for (const thrown of [new Error("boom"), new RangeError("x"), "text", null, undefined, 7, {}]) {
    assert.equal(refusalOf(thrown), "other", String(thrown));
  }
  const named = new Error("looks like one");
  named.name = "Security";
  assert.equal(refusalOf(named), "other");
});
