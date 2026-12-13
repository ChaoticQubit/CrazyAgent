import assert from "node:assert/strict";
import { shot, until } from "./settings-steps.mjs";

const asks = (url) => browser.execute((target) => window.open(target, "_blank") === null, url);

describe("The main window opens no new window its page asks for on the real desktop app and engine", () => {
  it("a page in the main window that asks for a new window gets none and stays on its own page", async () => {
    await until(async () => (await browser.execute(() => document.readyState)) === "complete", 30000,
      "the main window did not finish loading its page");
    const page = await browser.getUrl();
    assert.equal(await asks("https://example.com/"), true, "an https new window is opened");
    assert.equal(await asks("data:text/html,x"), true, "a data new window is opened");
    assert.equal(await browser.getUrl(), page, "the main window left its page");
    await shot("app-window-deny");
  });
});
