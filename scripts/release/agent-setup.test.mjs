import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { workflow } from "./workflow-text.mjs";

const SHELL = fileURLToPath(new URL("../../apps/desktop-shell/", import.meta.url));
const hooks = () => readFile(`${SHELL}windows-hooks.nsh`, "utf8");

/** Asserts that the texts stand in this order. Inputs: the whole text and its parts. */
function inOrder(text, parts) {
  let from = 0;
  for (const part of parts) {
    const at = text.indexOf(part, from);
    assert.ok(at >= 0, `missing or out of order: ${part}`);
    from = at + part.length;
  }
}

test("the Windows installer carries the hooks of the administrator step", async () => {
  const config = JSON.parse(await readFile(`${SHELL}tauri.windows.conf.json`, "utf8"));
  assert.equal(config.bundle.windows.nsis.installMode, "currentUser");
  assert.equal(config.bundle.windows.nsis.installerHooks, "./windows-hooks.nsh");
  const text = await hooks();
  assert.match(text, /File "\/oname=\$PLUGINSDIR\\crazyagent-agent-setup\.exe" "\$\{AGENT_SETUP\}"/u);
  assert.doesNotMatch(text, /\$INSTDIR\\/u, "nothing in the user's folder is started");
});

test("the installer asks once, names the four places, and never asks in a silent, passive or update run", async () => {
  const text = await hooks();
  const install = text.slice(text.indexOf("!macro NSIS_HOOK_POSTINSTALL"), text.indexOf("!macroend"));
  assert.equal(install.match(/MB_YESNO/gu).length, 1);
  inOrder(install, ["${IfNot} ${Silent}", "$PassiveMode <> 1", "$UpdateMode <> 1", '" needed\'', "$0 == 3",
    "the null device", "the drive-letter service", "Users itself, not what is in it",
    "the top folder of each fixed drive itself, not what is in it", "IDNO agent_places_end", '" offer\'']);
  for (const [, words] of text.matchAll(/MessageBox \S+ "([^"]*)"/gu)) {
    assert.ok(words.length < 1024, `${words.length} characters`);
  }
});

test("removing the app takes the step back only when the owner removes it, not when a new version replaces it", async () => {
  const text = await hooks();
  const removal = text.slice(text.indexOf("!macro NSIS_HOOK_PREUNINSTALL"));
  inOrder(removal, ["${IfNot} ${Silent}", "$UpdateMode <> 1", "$EXEDIR != $INSTDIR",
    'nsExec::ExecToLog \'"${AGENT_ACCESS}" leave\'']);
  assert.match(text, /!define AGENT_ACCESS "\$PROGRAMFILES64\\CrazyAgent Agent Access\\crazyagent-agent-access\.exe"/u);
});

test("a Windows release signs the lasting program before the installer's program carries it", async () => {
  const release = await workflow("release.yml");
  const own = '--target-dir "${CARGO_TARGET_DIR:-target}/crt-static"';
  inOrder(release, [
    "name: Build command line binaries",
    `cargo build --release --locked --target "$TARGET" -p crazyagent-win-setup --bin crazyagent-agent-access ${own}`,
    "name: Build desktop bundle",
    'node scripts/release/sign-windows.mjs "$access"',
    'CRAZYAGENT_AGENT_ACCESS="$(cygpath -aw "$access")"',
    `cargo build --release --locked --target "$TARGET" -p crazyagent-win-setup --bin crazyagent-agent-setup ${own}`,
    '-gt "$(stat -c %s "$access")"',
    'cp "$setup" apps/desktop-shell/binaries/crazyagent-agent-setup.exe',
    "for binary in apps/desktop-shell/binaries/*.exe",
  ]);
});
