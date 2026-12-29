import { readFileSync, statSync } from "node:fs";
import { isDeepStrictEqual } from "node:util";
import * as vscode from "vscode";

const LOCKED_FILE = "CRAZYAGENT_IDE_LOCKED_FILE";
const BYTES_MAX = 64 * 1024;

function lockedIn(file: string | undefined): [string, unknown][] {
  if (!file) return [];
  try {
    if (statSync(file).size > BYTES_MAX) return [];
    const read: unknown = JSON.parse(readFileSync(file, "utf8"));
    return typeof read === "object" && read !== null && !Array.isArray(read) ? Object.entries(read) : [];
  } catch {
    return [];
  }
}

/**
 * Holds the host's locked settings against the owner's own: the ones only those settings
 * apply are written back at start and on every change. Input: the editor's environment.
 * Output: what to dispose.
 */
export function holdSettings(env: Record<string, string | undefined>): vscode.Disposable[] {
  const locked = lockedIn(env[LOCKED_FILE]);
  if (locked.length === 0) return [];
  const apply = (): void => {
    const config = vscode.workspace.getConfiguration();
    for (const [key, value] of locked) {
      const own = config.inspect(key)?.globalValue;
      if (isDeepStrictEqual(own === undefined ? config.get(key) : own, value)) continue;
      void config.update(key, value, vscode.ConfigurationTarget.Global).then(undefined, () => undefined);
    }
  };
  apply();
  const changed = vscode.workspace.onDidChangeConfiguration((event) => {
    if (locked.some(([key]) => event.affectsConfiguration(key))) apply();
  });
  return [changed];
}
