import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { close, dispose, home, passProfile, settled, start, until } from "./harness.mjs";

/** Walks a project's Settings in the real app on a throwaway home: every section by its link in
 * the list and by its address, the back button, a choice that saves on the click, one by the
 * keyboard, and access that waits for its Save and the owner's sheet. Keeps a picture of each
 * section, dark and light, at three window sizes. macOS only:
 * `node apps/desktop-shell/test/live/settings.mjs <folder>`. */
const shots = resolve(process.argv[2]);
const SECTIONS = [
  ["settings", "General"], ["settings-overview", "Overview"], ["settings-pool", "Pool"], ["settings-mcp", "MCP servers"], ["settings-memory", "Memory"],
  ["settings-access", "Agent access"], ["settings-sandbox", "Sandbox"], ["settings-github", "GitHub"], ["settings-remove", "Remove project"],
];
const SIZES = [[760, 560], [900, 640], [1100, 760], [1600, 900]];

mkdirSync(shots, { recursive: true });
const project = join(home, "CrazyAgent", "demo");
mkdirSync(project, { recursive: true });
writeFileSync(join(project, "Cargo.toml"), "[workspace]\n");
const made = { HOME: home, PATH: "/usr/bin:/bin", GIT_AUTHOR_NAME: "Made Up", GIT_AUTHOR_EMAIL: "made@up.invalid", GIT_COMMITTER_NAME: "Made Up", GIT_COMMITTER_EMAIL: "made@up.invalid" };
for (const words of [["init", "-q"], ["add", "."], ["commit", "-qm", "first"]]) execFileSync("/usr/bin/git", ["-C", project, ...words], { env: made });
const answer = join(home, "answer");
writeFileSync(answer, join(home, "CrazyAgent"));

let app = await start(shots, { CRAZYAGENT_TEST_FOLDER_ANSWER: answer });

const press = async (label, within = ".frame-main") => {
  await app.tap(label, within);
  await settled(app);
};
const choose = async (label) => {
  await app.card(label);
  await settled(app);
};
const theme = (name) => app.page(`
  document.documentElement.style.setProperty("--dur-fast", "0ms");
  document.documentElement.setAttribute("data-theme", "${name}");
  return null`);
const pictures = async (name) => {
  for (const each of ["dark", "light"]) {
    await theme(each);
    await settled(app);
    await app.snapshot(`${name}-${each}`);
  }
};
/** Answers the owner's sheet once it has been up long enough to be read. */
const sheet = async (label) => {
  await until("the owner's sheet", () => app.page(`return document.querySelector(".ask-panel .btn.primary:not(:disabled)") !== null`));
  await press(label, ".ask-panel");
  await until("the sheet to close", () => app.page(`return document.querySelector(".ask-panel") === null`));
};
const hash = () => app.page("return location.hash");
const current = () => app.page(`
  return [".settings-nav", ".frame-tabs"].map((each) =>
    [...document.querySelectorAll(each + " a[aria-current=page]")].map((link) => link.innerText.trim()).join())`);

try {
  await app.page(`location.hash = "#/home"; return null`);
  await passProfile(app);
  await press("Choose folder");
  await press("Skip for now");
  await press("Add project");
  if (await app.page(`return document.querySelector(".ask-panel") !== null`)) await press("Allow", ".ask-panel");
  await until("a project in the sidebar", () => app.page(`return document.querySelectorAll(".frame-nav-pages button").length`));
  await press("demo", ".frame-nav");
  await press("Settings", ".frame-tabs");
  const root = await hash();
  assert.match(root, /^#\/project\/[^/]+\/settings$/u);

  for (const [segment, label] of SECTIONS) {
    await press(label, ".settings-nav");
    assert.equal(await hash(), root.replace(/settings$/u, segment));
    assert.deepEqual(await current(), [label, "Settings"]);
  }
  await app.page("history.back(); return null");
  await until("the section before", async () => (await hash()).endsWith("/settings-github"));
  await settled(app);
  assert.deepEqual(await current(), ["GitHub", "Settings"]);
  await app.page(`location.hash = ${JSON.stringify(`${root}-team`)}; return null`);
  await until("an unknown section to open General", async () => (await hash()) === root);

  for (const [width, height] of SIZES) {
    await app.size(width, height);
    for (const [segment] of SECTIONS) {
      await app.page(`location.hash = ${JSON.stringify(root.replace(/settings$/u, segment))}; return null`);
      await settled(app);
      await pictures(`${segment}-${width}`);
      const [across, room, bottom] = await app.page(`
        const main = document.querySelector(".frame-main");
        return [main.scrollWidth, main.clientWidth, Math.round(main.getBoundingClientRect().bottom)]`);
      assert.ok(across <= room, `${segment} at ${width} scrolls sideways: ${across} of ${room}`);
      assert.ok(bottom <= height, `${segment} at ${width} ends at ${bottom}, under the window`);
      const more = await app.page(`
        const main = document.querySelector(".frame-main");
        main.scrollTop = main.scrollHeight;
        return main.scrollTop > 0`);
      if (more) await pictures(`${segment}-end-${width}`);
    }
  }
  await app.size(760, 560);

  await app.page(`location.hash = ${JSON.stringify(root)}; return null`);
  await settled(app);
  await app.tap("", ".frame-main .switch-label");
  await app.shows("Saved");
  await pictures("platform-saved-760");
  await app.page(`[...document.querySelectorAll(".frame-main button.ui-card")].find((each) => each.innerText.startsWith("Merge commit")).focus(); return null`);
  await app.send("key", " ");
  await sheet("Confirm");
  await until("Merge commit by the keyboard", () => app.page(`
    return [...document.querySelectorAll(".frame-main button.ui-card")].some((each) => each.innerText.startsWith("Merge commit") && each.innerText.includes("Selected"))`));
  await pictures("landing-saved-760");

  await app.page(`location.hash = ${JSON.stringify(`${root}-access`)}; return null`);
  await settled(app);
  await choose("Full access");
  await pictures("access-unsaved-760");
  await press("Save agent access");
  await until("the owner's sheet", () => app.page(`return document.querySelector(".ask-panel") !== null`));
  await pictures("access-sheet-760");
  await press("Cancel", ".ask-panel");
  await app.shows("Not saved yet.");
  await press("Undo");
  await choose("Sandboxed");
  await press("Save agent access");
  await sheet("Confirm");
  await app.shows("Saved");
  await app.page(`document.querySelector(".frame-main").scrollTop = 0; return null`);
  await pictures("access-saved-760");

  await app.page(`location.hash = ${JSON.stringify(`${root}-sandbox`)}; return null`);
  await settled(app);
  await app.page(`document.querySelector(".frame-main input").focus(); return null`);
  for (const letter of "/usr/share") await app.send("key", letter);
  await press("Add folder");
  await app.shows("Not saved yet.");
  await pictures("folder-unsaved-760");
  await press("Save folders");
  await sheet("Confirm");
  await app.shows("Saved");
  await pictures("folder-saved-760");
  app.assertThrowaway();
  await close(app);
  app = null;
  console.log(`settings walked: ${SECTIONS.length} sections at ${SIZES.length} sizes`);
} finally {
  await dispose(app);
}
