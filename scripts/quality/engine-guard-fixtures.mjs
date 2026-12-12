import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";

import { ALLOWLIST } from "./engine-guard.mjs";

/** A Rust file path the guard tests plant their functions in. */
export const FILE = "crates/a/src/launch.rs";
/** The advice every engine guard problem ends with. */
export const ADVICE = `guard it against the engine root or name its guard in ${ALLOWLIST}`;

/**
 * A Rust function that builds a project sandbox and installs it, guarded or not.
 * Inputs: the function's name and whether it guards. Output: the function's text.
 */
export function builder(name, guarded) {
  const guard = guarded ? "        .guard_engine(engine)?\n" : "";
  return (
    `pub fn ${name}(root: &Path, engine: &Path, profile: &Path) -> Result<(), Error> {\n` +
    "    let sandbox = ProjectSandbox::new(&HOOKS, root, root, root, network())?\n" +
    `${guard}        .allow_read(root)?;\n` +
    "    sandbox.install(profile)?;\n" +
    "    Ok(())\n" +
    "}\n"
  );
}

/**
 * A throwaway git repository holding the given files, all tracked, and the allowlist.
 * Inputs: a map of relative path to text, and the allowlist. Output: the repository folder.
 */
export function repository(files, allow) {
  const root = mkdtempSync(path.join(tmpdir(), "engine-guard-"));
  execFileSync("git", ["init", "-q"], { cwd: root });
  for (const [name, text] of Object.entries({ ...files, [ALLOWLIST]: JSON.stringify(allow) })) {
    const file = path.join(root, name);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  execFileSync("git", ["add", "-A"], { cwd: root });
  return root;
}
