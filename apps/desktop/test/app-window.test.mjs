import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");

test("every app window denies the new windows its page asks for and opens nothing", () => {
  const rules = read("src-tauri/src/app_window.rs");
  const start = rules.indexOf("pub fn guarded<");
  assert.ok(start >= 0, "app_window.rs holds the window guard");
  const guard = rules.slice(start, rules.indexOf("\n}\n", start));
  assert.match(guard, /\.on_new_window\(\|_, _\| NewWindowResponse::Deny\)/, "a new window is denied");
  assert.doesNotMatch(guard, /open_link|outside|open::/, "the guard opens nothing");
  const lib = read("src-tauri/src/lib.rs");
  const built = lib.match(/WebviewWindowBuilder::new\(/g) ?? [];
  assert.equal(built.length, 2, "lib.rs builds the main window and the terminal wall");
  assert.equal((lib.match(/app_window::guarded\(/g) ?? []).length, built.length, "every window lib.rs builds is guarded");
  assert.doesNotMatch(lib, /\.on_navigation\(|\.on_web_resource_request\(|\.on_new_window\(/, "lib.rs sets no window rule of its own");
  const loads = [...lib.matchAll(/\.on_page_load\(/g)].map((found) => found.index);
  assert.equal(loads.length, 1, "the only page load hook in lib.rs is the test build's");
  const trial = lib.indexOf("fn trial(");
  assert.ok(trial >= 0 && loads[0] > trial, "that hook sits in the trial builder");
});
