import * as vscode from "vscode";
import type { Asked } from "./asked.js";
import { HostPty, type Level } from "./pty.js";
import type { Call } from "./session.js";

const ACCESS = "CRAZYAGENT_IDE_ACCESS";
const ACCESS_KEY = "crazyagent.ideAccess";
const RAISE = "Raise project access to use this.";
const ID = /^[a-z0-9-]{1,64}$/;

/** Every level with its profile and command in the manifest, narrowest first. */
const LEVELS: readonly { level: Level; name: string; part: string }[] = [
  { level: "sandboxed", name: "Sandboxed", part: "sandboxed" },
  { level: "own_branch", name: "Own branch", part: "ownBranch" },
  { level: "full", name: "Full access", part: "full" },
];

/** The project's level as the host named it, the narrowest when it named none. */
function projectLevel(env: Record<string, string | undefined>): Level {
  return LEVELS.find(({ level }) => level === env[ACCESS])?.level ?? "sandboxed";
}

/**
 * Offers a terminal at each level of access, in the list beside the plus and in the menu of the
 * terminal panel, where a level above the project's is greyed. The host opens each one and
 * refuses a level above the project's by itself. Inputs: the way to the host, if there is one,
 * and the editor's environment. Output: what to dispose.
 */
export function terminals(call: Call | undefined, env: Record<string, string | undefined>): vscode.Disposable[] {
  if (!call) return [];
  void vscode.commands.executeCommand("setContext", ACCESS_KEY, projectLevel(env));
  const { registerCommand } = vscode.commands;
  const raise = (): void => void vscode.window.showInformationMessage(RAISE);
  const offered = LEVELS.flatMap(({ level, name, part }) => {
    const options = (): vscode.ExtensionTerminalOptions => ({ name, pty: new HostPty(call, { level }) });
    return [
      vscode.window.registerTerminalProfileProvider(`crazyagent.${part}`, {
        provideTerminalProfile: () => new vscode.TerminalProfile(options()),
      }),
      registerCommand(`crazyagent.terminal.${part}`, () => vscode.window.createTerminal(options()).show()),
    ];
  });
  return [
    ...offered,
    registerCommand("crazyagent.terminal.ownBranchAbove", raise),
    registerCommand("crazyagent.terminal.fullAbove", raise),
  ];
}

/**
 * Shows the terminal of a command the owner ran from CrazyAgent, which types the command there
 * once it is shown. Input: the way to the host. Output: what does such an ask.
 */
export function showTerminal(call: Call) {
  return async ({ terminal }: Asked): Promise<boolean> => {
    if (typeof terminal !== "string" || !ID.test(terminal)) return false;
    const pty = new HostPty(call, { terminal });
    vscode.window.createTerminal({ name: "Project command", pty }).show();
    return pty.shown;
  };
}
