import assert from "node:assert/strict";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { close, dispose, home, passProfile, settled, start, until } from "./harness.mjs";

/** Walks every screen of the real app on a throwaway home and keeps a picture of each, dark and
 * light, plus a narrow and a wide window, prints the frame's measured boxes and fails when the
 * sidebar lists no project or the frame does not end at the window. Another step that finds
 * nothing is printed and skipped. macOS only:
 * `node apps/desktop-shell/test/live/tour.mjs <folder>`. */
const shots = resolve(process.argv[2]);
const LONG = "an-unusually-long-project-folder-name-that-keeps-going-past-the-sidebar";
const NAMES = ["demo", "second", LONG, ...Array.from({ length: 9 }, (_, at) => `project-${at + 1}`)];

mkdirSync(shots, { recursive: true });
for (const name of NAMES) mkdirSync(join(home, "CrazyAgent", name), { recursive: true });

let app = null;


const go = async (hash) => {
  await app.page(`location.hash = ${JSON.stringify(hash)}; return null`);
  await settled(app);
};
const theme = (name) => app.page(`
  document.documentElement.style.setProperty("--dur-fast", "0ms");
  document.documentElement.setAttribute("data-theme", "${name}");
  return null`);
const shot = async (name, themes = ["dark", "light"]) => {
  for (const each of themes) {
    await theme(each);
    await settled(app);
    await app.snapshot(`${name}-${each}`);
  }
  await theme("dark");
};
const measure = async (label) => console.log(label, JSON.stringify(await app.page(`
  const box = (query) => {
    const found = document.querySelector(query);
    if (!found) return null;
    const { top, bottom, left, right } = found.getBoundingClientRect();
    return [Math.round(left), Math.round(top), Math.round(right), Math.round(bottom)];
  };
  const main = document.querySelector(".frame-main");
  return { inner: [innerWidth, innerHeight], link: box("#link"), frame: box(".frame"), main: box(".frame-main"),
    scroll: main && [main.scrollHeight, main.clientHeight, main.scrollWidth, main.clientWidth],
    root: [document.getElementById("root").scrollHeight, document.getElementById("root").clientHeight] };`)));
const step = async (what, run) => {
  try {
    await run();
  } catch (error) {
    console.log(`skipped ${what}: ${error.message.split("\n")[0]}`);
  }
};
const press = async (label, within) => {
  await app.tap(label, within);
  await settled(app);
};

const sidebarRows = () => app.page(`return document.querySelectorAll(".frame-nav-pages button").length`);

const oneRow = async (width) => {
  const tops = await app.page(`return [...document.querySelectorAll(".frame-tabs .tab")].map((tab) => tab.offsetTop)`);
  assert.equal(new Set(tops).size, 1, `the project's ${tops.length} tabs are one row at ${width} px`);
};

const fits = async (what) => {
  const [bottom, height] = await app.page(`
    return [document.querySelector(".frame").getBoundingClientRect().bottom, innerHeight]`);
  assert.equal(Math.round(bottom), height, `the frame ends at the window ${what}`);
};

try {
  const answer = join(home, "answer");
  writeFileSync(answer, join(home, "CrazyAgent"));
  app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: answer });
  assert.equal(app.opened, 1180, "the window opens wide enough for every tab with its icon");
  await go("#/home");
  await shot("home-empty");
  await step("choosing the projects folder", async () => {
    await passProfile(app);
    await press("Choose folder", ".frame-main");
  });
  await step("leaving the first run", () => press("Skip for now", ".frame-main"));
  await shot("home-after-skip");
  await step("adding projects", async () => {
    for (let at = 0; at < NAMES.length; at += 1) {
      await press("Add project", ".frame-main");
      await step("an owner sheet", async () => {
        const asked = await app.page(`return document.querySelector(".ask-panel") !== null`);
        if (asked) await press("Allow", ".ask-panel");
      });
    }
  });
  await go("#/metrics");
  await go("#/home");
  await until("a project in the sidebar", sidebarRows);
  await fits("with a connected host");
  await app.page(`
    const line = document.createElement("p");
    line.textContent = "a host line";
    document.getElementById("link").append(line);
    return null`);
  await fits("under the host line");
  await app.page(`document.getElementById("link").textContent = ""; return null`);
  await shot("home");
  await measure("home");
  await app.size(640, 480);
  await settled(app);
  await shot("home-narrow", ["dark"]);
  await measure("home-narrow");
  await app.size(1600, 900);
  await settled(app);
  await shot("home-wide", ["dark"]);
  await app.size(900, 640);
  await settled(app);
  await press("demo", ".frame-nav");
  await shot("project-first");
  await oneRow(900);
  const id = await app.page(`return /^#\\/project\\/([^/]+)\\//.exec(location.hash)?.[1] ?? null`);
  assert.notEqual(id, null, "a project opened");
  {
    for (const tab of ["overview", "questions", "context", "process", "settings"]) {
      await go(`#/project/${id}/${tab}`);
      await shot(`project-${tab}`);
    }
    await measure("project-settings");
    await app.page(`const main = document.querySelector(".frame-main"); main.scrollTop = main.scrollHeight; return null`);
    await settled(app);
    const cut = await app.page(`
      const main = document.querySelector(".frame-main");
      const controls = main.querySelectorAll("button, input, textarea, select");
      return Math.round(controls[controls.length - 1].getBoundingClientRect().bottom - main.getBoundingClientRect().bottom)`);
    assert.ok(cut <= 0, `the last control of a long page is ${cut} px under it`);
    await shot("project-settings-end", ["dark"]);
    await app.size(640, 480);
    await settled(app);
    await shot("project-settings-narrow", ["dark"]);
    await app.size(760, 560);
    await settled(app);
    await oneRow(760);
    await app.size(1600, 900);
    await settled(app);
    await shot("project-settings-wide", ["dark"]);
    await app.size(900, 640);
    await settled(app);
    await step("the Full access sheet", async () => {
      await go(`#/project/${id}/settings-access`);
      await app.card("Full access");
      await settled(app);
      await press("Save agent access", ".frame-main");
      await until("the sheet", () => app.page(`return document.querySelector(".ask-panel") !== null`));
      await shot("sheet-full-access");
      await app.size(640, 480);
      await settled(app);
      await shot("sheet-full-access-narrow", ["dark", "light"]);
      await app.size(900, 640);
      await settled(app);
      await press("Cancel", ".ask-panel");
    });
  }
  await go("#/metrics");
  await shot("metrics");
  for (const area of ["accounts", "pools", "harnesses", "process", "quit", "sandbox", "service", "theme", "updates", "notifications", "github", "later"]) {
    await go(`#/settings/${area}`);
    await shot(`settings-${area}`);
  }
  const seen = await app.page(`
    const list = document.querySelector(".settings-nav").getBoundingClientRect();
    const open = document.querySelector(".settings-nav [aria-current]").getBoundingClientRect();
    return open.top >= list.top && open.bottom <= list.bottom`);
  assert.equal(seen, true, "the open area is in sight in the list of areas");
  await app.size(640, 480);
  await settled(app);
  await go("#/settings/pools");
  await shot("settings-pools-narrow", ["dark"]);
  await measure("settings-narrow");
  await app.size(900, 640);
  await settled(app);
  await go("#/settings/memory");
  await step("a dialog over the page", async () => {
    await press("Add a note", ".frame-main");
    await app.page(`
      const box = document.querySelector(".frame-main textarea");
      box.value = "A note for the tour.";
      box.dispatchEvent(new Event("input", { bubbles: true }))`);
    await press("Save", ".frame-main");
    await press("Delete", ".frame-main");
    const ring = await app.page(`
      const panel = document.querySelector(".page-overlay [role=dialog]");
      panel.focus({ focusVisible: true });
      return getComputedStyle(panel).outlineStyle`);
    assert.equal(ring, "none", "a page dialog wears no focus ring");
    await shot("dialog");
    await press("Cancel", ".page-overlay");
    assert.equal(await app.page(`return document.querySelector(".page-overlay")`), null, "the dialog closed");
  });
  await go("#/settings/accounts");
  await step("add account", async () => {
    await press("Add account", ".frame-main");
    await shot("add-account");
  });
  await go("#/settings/pools");
  await step("new pool", async () => {
    await press("New pool", ".frame-main");
    await shot("new-pool");
  });
  await go("#/home");
  await app.page(`document.querySelector(".frame-nav-pages button")?.focus({ focusVisible: true }); return null`);
  await settled(app);
  await shot("focus-sidebar", ["dark", "light"]);
  await step("closing", () => close(app));
  app = null;
} finally {
  await dispose(app);
}
