const { deepEqual, equal } = require("node:assert/strict");
const { describe, it } = require("node:test");
const { nextWatering, thirstiestFirst } = require("../app.js");

describe("windowsill", () => {
  it("says when a plant needs water", () => {
    equal(nextWatering({ every: 5, since: 1 }), "In 4 days");
    equal(nextWatering({ every: 5, since: 4 }), "Tomorrow");
    equal(nextWatering({ every: 5, since: 9 }), "Water today");
  });

  it("puts the thirstiest plant on top", () => {
    const calm = { name: "calm", every: 9, since: 0 };
    const dry = { name: "dry", every: 2, since: 2 };
    deepEqual(thirstiestFirst([calm, dry]), [dry, calm]);
  });
});
