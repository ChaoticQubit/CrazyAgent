import assert from "node:assert/strict";
import { waitUntil } from "./wait.mjs";

const STEP_MS = 30_000;
const QUIET_READS = 7;
const CHANGES_SHOWN = 6;
const CHANGE_CHARS = 160;
const PAGE_DOWN = "121 \uF72D bare";

/** Reads until the answer is truthy. Inputs: what is awaited and the read. Output: the answer. */
export const until = (what, read) => waitUntil(what, read, Boolean, STEP_MS);

/** Waits until the window's size, theme and content read the same several times in a row.
 * Input: the app. Output: nothing, or a failure when the page never stops changing. */
export async function settled(app) {
  let last = null;
  let same = 0;
  let reads = 0;
  const changes = [];
  const read = async () => {
    reads += 1;
    const now = await app.page(`
    return JSON.stringify([innerWidth, innerHeight, document.documentElement.dataset.theme, document.body.innerHTML])`);
    if (last !== null && now !== last) changes.push(changed(last, now));
    same = now === last ? same + 1 : 0;
    last = now;
    return same >= QUIET_READS;
  };
  await until("the page to settle", read).catch((error) => {
    console.error(`the page changed ${changes.length} times in ${reads} reads, last:\n${changes.slice(-CHANGES_SHOWN).join("\n")}`);
    throw error;
  });
}

/** Answers yes on the owner's sheet as a person does: reads it to its end with Page Down, presses
 * its button and sees it go. Input: the app. Output: when the button was pressed, or a failure
 * with the sheet's own words for why it is not confirmed. */
export async function agree(app) {
  const sheet = async () => JSON.parse(await app.page(`
    const button = document.querySelector(".ask-panel .btn.primary");
    return JSON.stringify(button === null ? null : {
      verb: button.innerText.trim(), armed: !button.disabled, read: button.getAttribute("aria-disabled") !== "true",
      says: document.getElementById("ask-more")?.innerText ?? "" })`));
  const open = await until("the owner's sheet", async () => {
    const now = await sheet();
    return now?.armed ? now : null;
  });
  let says = open.says;
  try {
    await until("the sheet read to its end", async () => {
      const now = await sheet();
      assert.ok(now !== null, "the sheet went before it was answered");
      says = now.says;
      if (now.read) return true;
      await app.send("stroke", PAGE_DOWN);
      return false;
    });
    const pressed = Date.now();
    await app.tap(open.verb, ".ask-panel");
    await until("the sheet to close", async () => {
      const now = await sheet();
      says = now?.says ?? says;
      return now === null;
    });
    return pressed;
  } catch (error) {
    console.error(`the owner's sheet says: ${says}`);
    throw error;
  }
}

/** The part of a page that differs between two reads, with a little before it. Inputs: the two
 * reads. Output: one line naming the place, the old text and the new. */
function changed(before, after) {
  let start = 0;
  while (start < before.length && before[start] === after[start]) start += 1;
  let end = 0;
  while (end < Math.min(before.length, after.length) - start && before.at(-1 - end) === after.at(-1 - end)) end += 1;
  const cut = (text) => text.slice(start, text.length - end).slice(0, CHANGE_CHARS);
  return `after ${before.slice(Math.max(0, start - CHANGE_CHARS), start)} | ${cut(before)} | ${cut(after)}`;
}

/** Passes the first run's profile step with a typed name. Input: the app, standing on Home. */
export async function passProfile(app) {
  await app.shows("Tell CrazyAgent about you");
  await settled(app);
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  await app.send("key", "Ada");
  await app.tap("Save and continue", ".frame-main");
  await app.shows("Choose your projects folder");
  await settled(app);
}

/** Leaves publishing off on the New project form, pressing its switch only when it is on, and
 * gives the name the keys again. Input: the running app, its form open. Output: nothing. */
export async function keepOffGitHub(app) {
  const find = `const found = [...document.querySelectorAll(".frame-main [role=switch]")]
    .find((each) => document.getElementById(each.getAttribute("aria-labelledby"))?.innerText === "Publish this project on GitHub");`;
  await settled(app);
  if (await app.page(`${find} return found?.getAttribute("aria-checked") === "true"`)) {
    await app.send("mouse", `${await app.page(`${find} found.scrollIntoView({ block: "center" });
      const box = found.getBoundingClientRect(); return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2)`)} 0`);
    await until("publishing off", () => app.page(`${find} return found?.getAttribute("aria-checked") === "false"`));
    await settled(app);
  }
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
}

/** What a run reads of the page and presses on it by name, the same on every system. Inputs: what
 * runs the body of a script in the page and what sends the system's own events, a press being
 * `mouse` with the point, the time held and the point it ends at. Output: the controls. */
export function controls(page, send) {
  const app = {
    text: () => page(`return document.querySelector(".frame-main")?.innerText ?? ""`),
    shows: (words) => until(`"${words}" on the page`, async () => (await app.text()).includes(words)),
    async tap(label, within = "body", held = 0, release = "") {
      const at = await until(`the "${label}" control`, () => page(`
        const found = [...document.querySelectorAll(${JSON.stringify(within)} + " :is(button, a, [role=tab])")].find((each) => each.innerText.trim() === ${JSON.stringify(label)});
        if (!found) return null;
        found.scrollIntoView({ block: "center" });
        const box = found.getBoundingClientRect();
        return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + box.height / 2);`));
      await send("mouse", `${at} ${held} ${release}`.trim());
    },
    async card(label) {
      const at = await until(`the "${label}" card`, () => page(`
        const found = [...document.querySelectorAll(".frame-main button.ui-card")]
          .find((each) => each.innerText.trim().split("\\n")[0] === ${JSON.stringify(label)});
        if (!found) return null;
        found.scrollIntoView({ block: "center" });
        const box = found.getBoundingClientRect();
        return Math.round(box.x + box.width / 2) + " " + Math.round(box.y + 12);`));
      await send("mouse", `${at} 0`);
    },
  };
  return app;
}
