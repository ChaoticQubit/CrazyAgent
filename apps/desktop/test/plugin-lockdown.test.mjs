import "./load-source.mjs";
import assert from "node:assert/strict";
import test from "node:test";

const { REMOVED_GLOBALS, REMOVED_NAVIGATOR, lockDown } = await import("../src/plugins/lockdown.ts");

/** A stand-in worker global: the removed globals on its prototype, as a webview puts them,
 * and a `navigator` whose prototype holds a `storage` getter with the three OPFS and quota
 * entry points. Input: whether `storage` can be deleted. Output: the global. */
function workerScope(deletable = true) {
  const storage = {
    getDirectory: async () => ({}), persist: async () => true, estimate: async () => ({}),
  };
  const navigatorProto = {};
  Object.defineProperty(navigatorProto, "storage", { get: () => storage, configurable: deletable });
  Object.defineProperty(navigatorProto, "serviceWorker", { get: () => ({}), configurable: true });
  const proto = Object.fromEntries(REMOVED_GLOBALS.map((name) => [name, function standIn() {}]));
  const scope = Object.create(proto);
  scope.navigator = Object.create(navigatorProto);
  return scope;
}

test("lockdown leaves navigator.storage unreachable", () => {
  const scope = workerScope();
  assert.equal(typeof scope.navigator.storage, "object");
  lockDown(scope);
  assert.equal("storage" in scope.navigator, false);
  assert.equal(scope.navigator.storage, undefined);
  assert.deepEqual(REMOVED_NAVIGATOR, ["storage", "serviceWorker"]);
});

test("lockdown leaves navigator.serviceWorker unreachable", () => {
  const scope = workerScope();
  assert.equal(typeof scope.navigator.serviceWorker, "object");
  lockDown(scope);
  assert.equal("serviceWorker" in scope.navigator, false);
});

test("lockdown leaves the origin private file system's getDirectory unreachable", () => {
  const scope = workerScope();
  lockDown(scope);
  assert.equal(scope.navigator.storage?.getDirectory, undefined);
  assert.equal("StorageManager" in scope, false, "no StorageManager to reach it through");
});

test("lockdown leaves storage persist unreachable", () => {
  const scope = workerScope();
  lockDown(scope);
  assert.equal(scope.navigator.storage?.persist, undefined);
});

test("lockdown leaves storage estimate unreachable", () => {
  const scope = workerScope();
  lockDown(scope);
  assert.equal(scope.navigator.storage?.estimate, undefined);
});

test("lockdown refuses to finish while navigator.storage stays reachable", () => {
  assert.throws(() => lockDown(workerScope(false)), /navigator\.storage is still reachable/u);
});

test("lockdown removes every removed global from the prototype chain", () => {
  const scope = workerScope();
  lockDown(scope);
  assert.deepEqual(REMOVED_GLOBALS.filter((name) => name in scope), []);
});
