import assert from "node:assert/strict";
import { test } from "node:test";

import { READY, rig, settle, states } from "./editor-rig.mjs";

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

const SENDING = { address: "ssh://git@far.invalid/x", branch: "main", commit: "a".repeat(40), subject: "first", commits: 2, new: false, lost: 0 };

/** An app whose host has `state.push` waiting and takes the answers. */
function pushing(state) {
  return rig(states([READY], {
    editor_ask: ({ action }) => {
      if (action.push !== undefined) {
        state.answers.push(action.push);
        if (state.gone) throw "editor_push_gone";
        state.push = undefined;
        return { answered: true };
      }
      return action === "page" ? { changes: false, push: state.push } : READY;
    },
  }));
}

test("a push of the editor is asked about once and its answer goes to the host", async () => {
  for (const approve of [true, false]) {
    const state = { push: { id: "1", fresh: true, sending: SENDING }, answers: [] };
    const app = pushing(state);
    await app.show();
    await app.second();
    await app.second();
    assert.equal(app.sheets.length, 1);
    const { ask } = app.sheets[0];
    assert.equal(ask.action, "Push?");
    assert.deepEqual(ask.rows, [["To", SENDING.address], ["Branch", "main"], ["Commit", "aaaaaaaaaaaa first"], ["Sends", "2 commits"]]);
    app.sheets[0].answer(approve);
    await settle();
    assert.deepEqual(state.answers, [{ id: "1", approve }]);
  }
});

test("a push that replaces or makes a branch says so", async () => {
  const state = { push: { id: "1", fresh: true, sending: { ...SENDING, new: true, commits: 1 } }, answers: [] };
  const app = pushing(state);
  await app.show();
  await app.second();
  assert.deepEqual(app.sheets[0].ask.rows[1], ["Branch", "main (new on the remote)"]);
  assert.deepEqual(app.sheets[0].ask.rows[3], ["Sends", "1 commit"]);
  state.push = { id: "2", fresh: true, sending: { ...SENDING, lost: 3 } };
  await app.second();
  assert.equal(app.sheets[0].dropped, true);
  assert.equal(app.sheets[1].ask.action, "Replace the remote branch?");
  assert.deepEqual(app.sheets[1].ask.rows.at(-1), ["Removes", "3 commits from the remote branch"]);
  assert.deepEqual(state.answers, []);
});

test("a push that stopped waiting takes its sheet away, and a late yes says nothing was sent", async () => {
  const state = { push: { id: "1", fresh: true, sending: SENDING }, answers: [] };
  const app = pushing(state);
  await app.show();
  await app.second();
  state.push = undefined;
  await app.second();
  assert.equal(app.sheets[0].dropped, true);
  assert.deepEqual(state.answers, []);
  Object.assign(state, { push: { id: "2", fresh: true, sending: SENDING }, gone: true });
  await app.second();
  app.sheets[1].answer(true);
  await settle();
  assert.ok(app.text().includes("Nothing was sent"));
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
