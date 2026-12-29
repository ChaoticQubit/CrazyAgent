import assert from "node:assert/strict";
import test from "node:test";
import { hashForAction } from "../frontend/go.js";

test("a go action names a route and nothing else does", () => {
  assert.equal(hashForAction("go:home"), "#/home");
  assert.equal(hashForAction("go:clone"), "#/clone");
  assert.equal(hashForAction("go:metrics"), "#/metrics");
  assert.equal(hashForAction("go:settings:pools"), "#/settings/pools");
  assert.equal(hashForAction("go:project:overview:a:b"), "#/project/a%3Ab/overview");
  for (const id of ["more", "go:", "go:project:overview:", "go:project:Bad:p1", "go:settings:a:b", "go:clone:x", "go:metrics:x", "go:http:x", 7]) {
    assert.equal(hashForAction(id), null, String(id));
  }
});
