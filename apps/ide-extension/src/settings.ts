import { readFileSync, statSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import * as vscode from "vscode";

const LOCKED_FILE = "CRAZYAGENT_IDE_LOCKED_FILE";
const BYTES_MAX = 64 * 1024;

/** The settings the host's file names, none when it is absent, too large or no object. */
function namedIn(file: string | undefined): Map<string, unknown> {
  const none = new Map<string, unknown>();
  if (file === undefined || file === "") return none;
  try {
    if (statSync(file).size > BYTES_MAX) return none;
    const named: unknown = JSON.parse(readFileSync(file, "utf8"));
    if (named === null || typeof named !== "object" || Array.isArray(named)) return none;
    return new Map(Object.entries(named));
  } catch {
    return none;
  }
}

/** Writes one setting into the owner's own when what holds there is something else. */
function restore(key: string, value: unknown): void {
  const settings = vscode.workspace.getConfiguration();
  const set = settings.inspect(key);
  const holds = set?.globalValue === undefined ? settings.get(key) : set.globalValue;
  if (isDeepStrictEqual(holds, value)) return;
  settings.update(key, value, vscode.ConfigurationTarget.Global).then(undefined, () => undefined);
}

/**
 * Keeps the settings the host locks as the host wrote them: a change of one is undone, at the
 * start and later. Input: the editor's environment. Output: what to dispose.
 */
export function keepSettings(env: Record<string, string | undefined>): vscode.Disposable[] {
  const named = namedIn(env[LOCKED_FILE]);
  named.forEach((value, key) => restore(key, value));
  if (named.size === 0) return [];
  return [
    vscode.workspace.onDidChangeConfiguration((change) => {
      named.forEach((value, key) => {
        if (change.affectsConfiguration(key)) restore(key, value);
      });
    }),
  ];
}
