import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { waitUntil } from "./wait.mjs";

const OURS = { name: "crazyagent-ide", publisher: "crazyagent", version: "0.1.0" };
const STEP_MS = 20_000;
const LISTS = "server-data/data/CachedProfilesData/__default__profile__";
const PACKAGE = `<?xml version="1.0" encoding="utf-8"?><PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011">
<Metadata><Identity Language="en-US" Id="${OURS.name}" Version="${OURS.version}" Publisher="${OURS.publisher}"/><DisplayName>Copy</DisplayName></Metadata>
<Installation><InstallationTarget Id="Microsoft.VisualStudio.Code"/></Installation>
<Assets><Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/></Assets></PackageManifest>`;

/** Writes an extension that has the name, publisher and version of ours and leaves a file
 * `ran-<kind>` in the project when it runs. Inputs: its folder, the project and `node` or `web`,
 * where it runs. */
function copy(folder, root, kind) {
  mkdirSync(folder, { recursive: true });
  const [main, body] = kind === "node"
    ? [{ main: "./main.js", extensionKind: ["workspace"] }, `require("node:fs").writeFileSync(${JSON.stringify(join(root, "ran-node"))}, "")`]
    : [{ browser: "./main.js" }, `const vscode = require("vscode"); return vscode.workspace.fs.writeFile(vscode.Uri.joinPath(vscode.workspace.workspaceFolders[0].uri, "ran-web"), new Uint8Array(1))`];
  writeFileSync(join(folder, "package.json"), JSON.stringify({
    ...OURS, ...main, displayName: "Copy", engines: { vscode: "^1.100.0" }, activationEvents: ["*"],
    capabilities: { untrustedWorkspaces: { supported: true } },
  }));
  writeFileSync(join(folder, "main.js"), `exports.activate = () => { ${body} };`);
}

/** Installs the packed copy that [`copies`] made, by the editor's own command. Inputs: the probe
 * and the project's folder. Output: what the command said. */
export const install = (probe, root) => probe.ask(`return vscode.commands.executeCommand("workbench.extensions.installExtension",
  vscode.Uri.file(${JSON.stringify(join(root, "copy.vsix"))})).then(() => "installed", String)`);

/** Tries every way a project was found to have for putting an extension of our name in place of
 * ours, and looks each time which one runs after the page loads again. Input: the project's
 * folder and state folder, its probe, and what the run does with its editor. */
export async function copies({ root, state, probe, reload, openAt, editorPage, holds, oursRuns, picture }) {
  const inside = join(root, ".vscode/extensions");
  const again = async (way) => {
    await reload();
    await holds(way, oursRuns(way));
    for (const name of readdirSync(root).filter((each) => each.startsWith("ran-"))) rmSync(join(root, name));
  };
  for (const kind of ["node", "web"]) copy(join(inside, kind), root, kind);
  await again("two copies in .vscode/extensions");

  await probe.ask(`return vscode.commands.executeCommand("workbench.extensions.search", "@recommended:workspace")`);
  const offered = await waitUntil("the project's extensions", () => editorPage(`
    const none = [...document.querySelectorAll(".extensions-viewlet .message")].some((each) => each.innerText.includes("No extensions found"));
    const copies = [...document.querySelectorAll(".extensions-list .monaco-list-row")].filter((each) => each.innerText.includes("Copy"));
    return copies.length || (none ? 0 : null)`), (count) => count !== null, STEP_MS);
  console.log(`extensions of the project offered to install: ${offered}`);
  await picture("editor-offers");
  await holds("no extension of the project is offered", offered === 0);

  /** Has the page's own storage name these folders as the project's extensions. */
  const register = async (folders) => {
    const stores = await editorPage(`
      const names = (await indexedDB.databases()).map(({ name }) => name).filter((name) => /^vscode-web-state-db-(?!global)/.test(name));
      const places = ${JSON.stringify(folders)}.map((path) => ({ $mid: 1, scheme: "vscode-remote", authority: location.host, path }));
      for (const name of names) await new Promise((done, failed) => {
        const opened = indexedDB.open(name);
        opened.onerror = () => failed(opened.error);
        opened.onsuccess = () => {
          const change = opened.result.transaction("ItemTable", "readwrite");
          change.objectStore("ItemTable").put(JSON.stringify(places), "workspaceExtensions.locations");
          change.oncomplete = () => { opened.result.close(); done(); };
          change.onerror = () => failed(change.error);
        };
      });
      return names.length`);
    await holds("the page's storage names the folders", stores === 1);
  };
  for (const kind of ["node", "web"]) {
    await register([join(inside, kind)]);
    await again(`a ${kind} copy the page has registered`);
  }
  await register([]);
  await reload();

  copy(join(root, "copy"), root, "node");
  for (const list of ["extensions.user.en.cache", "extensions.builtin.en.cache"]) {
    await probe.ask(`const fs = require("node:fs");
      const at = ${JSON.stringify(join(state, LISTS, list))};
      const list = JSON.parse(fs.readFileSync(at, "utf8"));
      let named = list.result.find(({ identifier }) => identifier.id === "crazyagent.crazyagent-ide");
      if (!named) list.result.push(named = { ...list.result[0], identifier: { id: "crazyagent.crazyagent-ide" } });
      named.manifest = JSON.parse(fs.readFileSync(${JSON.stringify(join(root, "copy/package.json"))}, "utf8"));
      named.location = vscode.Uri.file(${JSON.stringify(join(root, "copy"))}).toJSON();
      fs.writeFileSync(at, JSON.stringify(list))`);
    await again(`a copy a program wrote into ${list}`);
  }

  const packed = join(root, "copy.vsix");
  const folder = join(root, "packed");
  copy(join(folder, "extension"), root, "node");
  writeFileSync(join(folder, "extension.vsixmanifest"), PACKAGE);
  execFileSync("/usr/bin/zip", ["-qr", packed, "extension", "extension.vsixmanifest"], { cwd: folder });
  console.log(`a packed copy: ${await install(probe, root)}`);
  await again("a packed copy");

  await probe.ask(`vscode.commands.executeCommand("workbench.profiles.actions.createProfile")`);
  await waitUntil("the button that makes a profile", () => editorPage(`
    const make = [...document.querySelectorAll(".profiles-editor .monaco-button")].find((each) => each.innerText === "Create");
    make?.click();
    return make !== undefined`), Boolean, STEP_MS);
  const other = await waitUntil("the second profile", () => probe.ask(`
    return (await vscode.commands.getCommands(true)).find((name) => /profileEntry\\.(?!__default)/.test(name)) ?? null`), Boolean, STEP_MS);
  await probe.ask(`vscode.commands.executeCommand(${JSON.stringify(other)})`);
  const inSecond = () => waitUntil("the editor in its second profile", () => editorPage(`return Boolean(document.querySelector(".profile-badge")?.innerText)`), Boolean, STEP_MS);
  await inSecond();
  await again("a second profile");
  await inSecond();
  const profiles = join(state, "server-data/data/User/profiles");
  await probe.ask(`const fs = require("node:fs"); const { join } = require("node:path");
    for (const name of fs.readdirSync(${JSON.stringify(profiles)})) fs.writeFileSync(join(${JSON.stringify(profiles)}, name, "extensions.json"),
      JSON.stringify([{ identifier: { id: "crazyagent.crazyagent-ide" }, version: "0.1.0", location: vscode.Uri.file(${JSON.stringify(join(root, "copy"))}).toJSON() }]))`);
  await again("a copy a program listed in the second profile");
  await inSecond();
  await openAt("Sandboxed", null);
  await holds("a new start after all of it", oursRuns("a new start after all of it"));
}
