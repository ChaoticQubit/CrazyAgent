import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const ROOT = fileURLToPath(new URL("../../../", import.meta.url));
const SOURCES = [
  "apps/host/src", "apps/desktop-shell/src", "apps/tui/src", "crates/host_client/src", "crates/kernel",
  "crates/native_terminal/src", "plugins",
];
const NOT_LINUX_OR_TEST = /(^|\/)(tests?|macos|windows)(\/|\.rs$)|(^|\/|_)(tests|rows)(\/|\.rs$)|(^|\/)test_|_tests\/|(copy|shell)_acts\.rs$|fixture|seatbelt|\/win_/u;
const TEST_MODULE = /^( *)#\[cfg\((?:all\()?test.*\n(?:\1#.*\n)*\1(?:pub(?:\(crate\))? )?mod \w+ \{\n(?:.*\n)*?\1\}\n/gmu;
const AT_A_PATH = /(?<![\w.}\]-])\/(?:usr\/)?(?:local\/)?s?bin\/([A-Za-z][\w+.-]*)/gu;
const BY_NAME = /(?:Command::new|\bresolve|\bresolve_program|\bprogram_words)\(\s*"([A-Za-z][\w+.-]*)"/gu;

/** The Debian package of each program the app cannot work without. */
const NEEDED = {
  bwrap: "bubblewrap", curl: "curl", git: "git", ps: "procps", tar: "tar", "xdg-open": "xdg-utils",
};
/** The Debian package of each program the app works without. */
const HELPFUL = {
  gh: "gh", gio: "libglib2.0-bin", gsettings: "libglib2.0-bin", "notify-send": "libnotify-bin",
  slirp4netns: "slirp4netns", ssh: "openssh-client", systemctl: "systemd",
  "iptables-save": "iptables", "iptables-restore": "iptables",
  "ip6tables-save": "iptables", "ip6tables-restore": "iptables",
};
/** Programs no package is asked for: part of every Debian system, or inside the app. */
const ALWAYS_THERE = ["bash", "cat", "env", "false", "getconf", "id", "locale", "nice", "nohup", "perl", "printenv", "sh", "tmux", "true"];
/** Programs the app's own installers put there. */
const INSTALLED_BY_THE_APP = ["npm"];
/** Programs the package never asks for, named or not: the update dialog's, one per desktop. */
const NEVER_ASKED_FOR = ["kdialog", "zenity"];
/** Programs only a Windows start names. */
const WINDOWS_ONLY = ["powershell.exe"];
/** Programs only a macOS start names. */
const MACOS_ONLY = ["defaults", "launchctl", "nc", "open", "osascript", "sandbox-exec", "security", "sysctl", "trash", "zsh"];
/** What a crate the shell links starts: the updater asks for the password to install a package. */
const BY_THE_UPDATER = "pkexec | policykit-1";

const files = execFileSync("git", ["ls-files", "-z", "--", ...SOURCES], { cwd: ROOT, encoding: "utf8" })
  .split("\0")
  .filter((path) => path.endsWith(".rs") && !NOT_LINUX_OR_TEST.test(path));
const code = files.map((path) => {
  const text = readFileSync(`${ROOT}${path}`, "utf8").replace(TEST_MODULE, "");
  return [path, text.replace(/^\s*\/\/.*$/gmu, "")];
});
const deb = JSON.parse(readFileSync(`${ROOT}apps/desktop-shell/tauri.linux.conf.json`, "utf8")).bundle.linux.deb;
const known = [...Object.keys(NEEDED), ...Object.keys(HELPFUL), ...ALWAYS_THERE, ...INSTALLED_BY_THE_APP, ...WINDOWS_ONLY, ...MACOS_ONLY];

test("every outside program the code names has a package or a reason to have none", () => {
  const unlisted = code.flatMap(([path, text]) => [AT_A_PATH, BY_NAME]
    .flatMap((form) => [...text.matchAll(form)])
    .filter((found) => !known.includes(found[1]) && !NEVER_ASKED_FOR.includes(found[1]))
    .map((found) => `${found[1]} in ${path}`));
  assert.deepEqual(unlisted, []);
});

test("every listed program is still named by the code", () => {
  const all = code.map(([, text]) => text).join("\n");
  const gone = known.filter((name) => !all.includes(`"${name}"`) && !all.includes(`bin/${name}`));
  assert.deepEqual(gone, []);
});

test("the Linux package depends on what is needed and recommends what helps", () => {
  const packages = (table) => [...new Set(Object.values(table))].sort();
  assert.deepEqual([...deb.depends].sort(), packages(NEEDED));
  assert.deepEqual([...deb.recommends].sort(), [...packages(HELPFUL), BY_THE_UPDATER].sort());
  assert.match(readFileSync(`${ROOT}apps/desktop-shell/Cargo.toml`, "utf8"), /^tauri-plugin-updater /mu);
});
