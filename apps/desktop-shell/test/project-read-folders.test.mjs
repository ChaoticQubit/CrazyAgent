import assert from "node:assert/strict";
import test from "node:test";
import { loadPlugin, ok, refused, texts } from "./fake-host.mjs";

const PAGE = { page: "settings-sandbox", target: { kind: "project", id: "p1" } };
const LATER = "Agents read these folders as they were when the agent started: a file added later can be read after its next start. A folder that holds a place for keys or sign-ins can be read but not listed.";

/** Draws the Sandbox page of a project that shares some folders. Inputs: the folders and the host's
 * answer to how they are read. Output: the plugin and the lines of both clients' pages. */
async function drawn(paths, answer) {
  const plugin = await loadPlugin("project-ui", {
    "project_policy.get": ok({ policy: null, read_paths: paths, hidden_paths: [], version: "1" }),
    "project_policy.read_folders": answer,
  });
  const { desktop, tui } = await plugin.renderBoth(PAGE);
  return { plugin, pages: [texts(desktop.page), texts(tui.page)] };
}

const LEFT_OUT = [
  ["too_many", "Left out, agents can't read this folder: it holds more than 32,768 files and folders. Add a smaller folder inside it."],
  ["too_deep", "Left out, agents can't read this folder: it holds folders more than 64 levels down. Add a folder inside it."],
  ["unreadable", "Left out, agents can't read this folder: CrazyAgent couldn't open it."],
  ["needs_landlock", "Left out, agents can't read this folder: Landlock, the part of Linux needed to open one folder safely, is missing or turned off. It needs Linux 6.7 or newer with Landlock turned on. If your Linux is older, install your system's updates or move to a newer version of your system, such as Ubuntu 24.04. If it is new enough, add landlock to the lsm= list in Linux's startup settings to turn Landlock on. Then restart this computer."],
  ["missing", "Left out, agents can't read this folder: it isn't there any more."],
  ["not_folder", "Left out, agents can't read this folder: it is no longer a folder."],
  ["credentials", "Left out, agents can't read this folder: it now holds or sits in a place for keys or sign-ins, such as .ssh or .aws."],
  ["refused", "Left out, agents can't read this folder: the sandbox no longer allows it."],
];

test("a folder agents on Linux can't read says so and why right below its path", async () => {
  for (const [read, line] of LEFT_OUT) {
    const { pages } = await drawn(["/srv/a", "/srv/b"], ok([{ path: "/srv/a", read: "whole" }, { path: "/srv/b", read }]));
    for (const page of pages) {
      const at = page.indexOf("/srv/b");
      assert.ok(at >= 0 && page.slice(at + 1, at + 3).includes(line), `${read}: ${page.join(" | ")}`);
      assert.equal(page.filter((each) => each.startsWith("Left out")).length, 1);
      assert.ok(!page.includes(LATER));
    }
  }
});

test("folders given file by file say once what differs on Linux, and one not listed says it on its row", async () => {
  const { pages } = await drawn(["/srv/a", "/srv/b"], ok([{ path: "/srv/a", read: "listed" }, { path: "/srv/b", read: "unlisted" }]));
  const line = "Agents can open its files by name but can't list it, because it holds a place for keys or sign-ins.";
  for (const page of pages) {
    assert.equal(page.filter((each) => each === LATER).length, 1);
    assert.ok(page.indexOf(line) > page.indexOf("/srv/b"));
    assert.ok(!page.some((each) => each.startsWith("Left out")));
  }
});

test("a host that tells nothing leaves the folders as they are, and one without folders is not asked", async () => {
  const bare = await drawn(["/srv/a"], ok([]));
  for (const page of bare.pages) {
    assert.ok(page.includes("/srv/a") && page.includes("Agents can read these folders and never change them."));
    assert.ok(!page.some((each) => /Linux|Left out|as they were|couldn't check/.test(each)));
  }
  const none = await drawn([], ok([]));
  assert.ok(!none.plugin.calls.some(([capability]) => capability === "project_policy.read_folders"));
});

test("folders that could not be checked are shown with that said", async () => {
  const { pages } = await drawn(["/srv/a"], refused("offline"));
  for (const page of pages) {
    assert.ok(page.includes("/srv/a") && page.includes("CrazyAgent couldn't check whether agents can read these folders (offline)."));
  }
});
