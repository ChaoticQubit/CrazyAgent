import assert from "node:assert/strict";
import { test } from "node:test";

import { READY, rig, states } from "./editor-rig.mjs";

test("the editor's button for the Changes page opens that project's page, once", async () => {
  let wanted = false;
  const app = rig(states([READY], {
    editor_ask: ({ action }) => {
      if (action !== "page") return READY;
      const told = { changes: wanted, project: "p2" };
      wanted = false;
      return told;
    },
  }));
  await app.show();
  await app.second();
  assert.equal(app.hash(), "#/project/p1/ide");
  wanted = true;
  await app.second();
  assert.equal(app.hash(), "#/project/p1/changes");
});

test("a host that cannot say whether the page is asked for changes nothing", async () => {
  const app = rig(states([READY], {
    editor_ask: ({ action }) => {
      if (action === "page") throw "editor_not_open";
      return READY;
    },
  }));
  await app.show();
  await app.second();
  await app.second();
  assert.equal(app.hash(), "#/project/p1/ide");
  assert.ok(app.names().filter((name) => name === "page").length >= 2);
  assert.ok(app.named("Close editor"), "the editor still shows");
});

test("the button works from an editor in its own window, whatever the app shows", async () => {
  let wanted = false;
  let apart = false;
  const app = rig(states([READY], {
    editor_place: () => ({ lost: false, apart }),
    editor_window: (asked) => {
      apart = asked.apart;
      return null;
    },
    editor_ask: ({ action }) => {
      if (action !== "page") return READY;
      const told = { changes: wanted };
      wanted = false;
      return told;
    },
  }));
  const asks = () => app.names().filter((name) => name === "page").length;
  await app.show();
  await app.tap("Open in its own window");
  await app.leave();
  wanted = true;
  await app.second();
  assert.equal(app.hash(), "#/project/p1/changes");
  await app.show();
  await app.tap("Show it here");
  await app.leave();
  const before = asks();
  await app.second();
  assert.equal(asks(), before, "an editor nobody sees is not asked");
});

test("an editor window the owner closed is asked about no more", async () => {
  let apart = false;
  const app = rig(states([READY], {
    editor_place: () => ({ lost: false, apart }),
    editor_window: (asked) => {
      apart = asked.apart;
      return null;
    },
    editor_ask: ({ action }) => (action === "page" ? { changes: false, apart } : READY),
  }));
  const asks = () => app.names().filter((name) => name === "page").length;
  await app.show();
  await app.tap("Open in its own window");
  await app.leave();
  await app.second();
  assert.ok(asks() > 0, "an editor in its own window is asked about");
  apart = false;
  await app.second();
  const before = asks();
  await app.second();
  assert.equal(asks(), before);
});
