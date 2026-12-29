import assert from "node:assert/strict";
import test from "node:test";

const FRONTEND = new URL("../frontend/", import.meta.url);
const {
  DEFAULT_AREA, DEFAULT_TAB, formatRoute, matches, parseRoute, routeKey, withSegment,
} = await import(new URL("route.js", FRONTEND).href);

const HOME = { name: "home" };

test("an unknown, malformed or non-text hash goes Home", () => {
  const bad = [
    "", "#", "#/", "#/home/extra", "#/nope", "#/project", "#/project/", "#/project/a/b/c",
    "#/settings/a/b", "#/project/%E0%A4%A/overview", "#/project/p1/Bad Tab", "#/project/p1/../x",
    "#/settings/UPPER", "#/project//overview", `#/project/${"x".repeat(257)}/overview`,
    "#/project/%00/overview", "#/project/p1/-lead",
  ];
  for (const hash of bad) assert.deepEqual(parseRoute(hash), HOME, JSON.stringify(hash));
  for (const hash of [null, undefined, 7, {}, []]) assert.deepEqual(parseRoute(hash), HOME);
});

test("a valid hash reads into its route and a missing segment takes the default", () => {
  assert.deepEqual(parseRoute("#/home"), HOME);
  assert.deepEqual(parseRoute("#/project/p1/changes"), { name: "project", id: "p1", tab: "changes" });
  assert.deepEqual(parseRoute("#/project/p1"), { name: "project", id: "p1", tab: DEFAULT_TAB });
  assert.deepEqual(parseRoute("#/settings/pools"), { name: "settings", area: "pools" });
  assert.deepEqual(parseRoute("#/settings"), { name: "settings", area: DEFAULT_AREA });
  assert.deepEqual(parseRoute("#/project/p1/changes?section=x"), { name: "project", id: "p1", tab: "changes" });
  assert.deepEqual(parseRoute("#/project/a%2Fb/agents"), { name: "project", id: "a/b", tab: "agents" });
});

test("format and parse are inverses for every route", () => {
  const routes = [
    HOME,
    { name: "project", id: "p 1/é", tab: "overview" },
    { name: "project", id: "x".repeat(256), tab: "ide" },
    { name: "settings", area: "app-plugins" },
    { name: "clone" },
  ];
  for (const route of routes) assert.deepEqual(parseRoute(formatRoute(route)), route);
  assert.equal(formatRoute(HOME), "#/home");
  assert.equal(formatRoute({ name: "project", id: "p1", tab: "agents" }), "#/project/p1/agents");
});

test("a route key and a pattern match by exact name, with * for every route", () => {
  assert.equal(routeKey(HOME), "home");
  assert.equal(routeKey({ name: "project", id: "p1", tab: "agents" }), "project/agents");
  assert.equal(routeKey({ name: "settings", area: "pools" }), "settings/pools");
  assert.ok(matches("*", HOME));
  assert.ok(matches("home", HOME));
  assert.ok(!matches("project/agents", HOME));
  assert.ok(matches("project/agents", { name: "project", id: "z", tab: "agents" }));
  assert.ok(!matches("project/agents", { name: "project", id: "z", tab: "ide" }));
});

test("the clone page has its own address and no segments under it", () => {
  assert.deepEqual(parseRoute("#/clone"), { name: "clone" });
  assert.equal(formatRoute({ name: "clone" }), "#/clone");
  assert.equal(routeKey({ name: "clone" }), "clone");
  assert.deepEqual(parseRoute("#/clone/x"), HOME);
  assert.ok(matches("clone", { name: "clone" }) && !matches("home", { name: "clone" }));
});

test("with a segment keeps the family and the id and refuses home", () => {
  assert.deepEqual(withSegment({ name: "project", id: "p1", tab: "agents" }, "ide"),
    { name: "project", id: "p1", tab: "ide" });
  assert.deepEqual(withSegment({ name: "settings", area: "pools" }, "memory"),
    { name: "settings", area: "memory" });
  assert.throws(() => withSegment(HOME, "x"), /route invariant/u);
  assert.throws(() => withSegment({ name: "project", id: "p1", tab: "agents" }, "Bad"), /route invariant/u);
});

test("the metrics route reads and writes its own hash and matches its own places", () => {
  const route = parseRoute("#/metrics");
  assert.deepEqual(route, { name: "metrics" });
  assert.equal(formatRoute(route), "#/metrics");
  assert.equal(routeKey(route), "metrics");
  assert.deepEqual(parseRoute("#/metrics/extra"), HOME);
});
