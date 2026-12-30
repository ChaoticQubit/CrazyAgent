import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";
import { waitUntil } from "./wait.mjs";

const START_MS = 90_000;
const SETTLE_MS = 3000;

/** An extension of the run's own that sits among the ones the editor's build ships, which no
 * allow list holds back. It runs each body left in the project's `.probe` folder with the
 * editor's interface in reach and leaves what that gave beside it. Only the newest one answers. */
const MANIFEST = {
  name: "live-probe", publisher: "live", version: "1.0.0", main: "./main.js",
  engines: { vscode: "^1.100.0" }, extensionKind: ["workspace"], activationEvents: ["*"],
  capabilities: { untrustedWorkspaces: { supported: true } },
};

const MAIN = `const { mkdirSync, readdirSync, readFileSync, renameSync, unlinkSync, writeFileSync } = require("node:fs");
const { join } = require("node:path");
const vscode = require("vscode");
const Body = Object.getPrototypeOf(async () => {}).constructor;
const kept = {};
exports.activate = () => {
  const drop = join(vscode.workspace.workspaceFolders[0].uri.fsPath, ".probe");
  mkdirSync(drop, { recursive: true });
  const put = (name, value) => {
    writeFileSync(join(drop, name + ".tmp"), JSON.stringify(value === undefined ? null : value));
    renameSync(join(drop, name + ".tmp"), join(drop, name));
  };
  put("here", process.pid);
  const turns = setInterval(() => {
    if (readFileSync(join(drop, "here"), "utf8") !== String(process.pid)) return clearInterval(turns);
    for (const name of readdirSync(drop).filter((each) => each.endsWith(".ask"))) {
      const body = readFileSync(join(drop, name), "utf8");
      unlinkSync(join(drop, name));
      const told = (value) => put(name.replace(".ask", ".out"), value);
      Promise.resolve().then(() => new Body("vscode", "require", "kept", body)(vscode, require, kept))
        .then((value) => told({ value }), (error) => told({ error: String(error && error.stack || error) }));
    }
  }, 100);
};
`;

/** The addresses the editor asks by itself, which a run sends to a closed port instead. */
const ASKED = /https:\/\/(?:raw\.githubusercontent\.com|open-vsx\.org)/gu;

/** Puts the probe among the extensions of an installed build, and keeps the build from asking
 * anything of the gallery and the update list. Input: the build's folder. */
export function installProbe(build) {
  const product = join(build, "product.json");
  writeFileSync(product, readFileSync(product, "utf8").replace(ASKED, "http://127.0.0.1:9"));
  const folder = join(build, "extensions", "live-probe");
  mkdirSync(folder, { recursive: true });
  writeFileSync(join(folder, "package.json"), JSON.stringify(MANIFEST));
  writeFileSync(join(folder, "main.js"), MAIN);
}

/** Runs bodies in the extension host of the editor open on a project. Input: the project's
 * folder. Output: `fresh`, which does what starts an editor or loads its page again and waits
 * for the new extension host, and `ask`, which runs a body with `vscode`, `require` and `kept`
 * in reach and gives its answer. */
export function probeOf(project) {
  const drop = join(project, ".probe");
  let calls = Date.now();
  const read = (name) => (existsSync(join(drop, name)) ? JSON.parse(readFileSync(join(drop, name), "utf8")) : null);
  return {
    async fresh(start) {
      const last = read("here");
      await start();
      await waitUntil("the probe in a new extension host", () => read("here"), (pid) => pid !== null && pid !== last, START_MS);
      await pause(SETTLE_MS);
    },
    async ask(body, ms = 30_000) {
      const name = String((calls += 1));
      writeFileSync(join(drop, `${name}.tmp`), body);
      renameSync(join(drop, `${name}.tmp`), join(drop, `${name}.ask`));
      const told = await waitUntil(`an answer from the extension host to ${body.slice(0, 80)}`, () => read(`${name}.out`), Boolean, ms);
      assert.equal(told.error, undefined);
      return told.value;
    },
  };
}
