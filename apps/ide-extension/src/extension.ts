import * as vscode from "vscode";
import { agentsView } from "./agents.js";
import { doAsked } from "./asked.js";
import { changesView } from "./changes-view.js";
import { changeComments } from "./comments.js";
import { contextView } from "./context.js";
import { gitRelay } from "./git-relay.js";
import { editAnywayCommand } from "./readonly.js";
import { reveal } from "./reveal.js";
import { sourceControl } from "./scm.js";
import { connectHost, type Call } from "./session.js";
import { changeSets } from "./sets.js";
import { keepSettings } from "./settings.js";
import { endShells } from "./shells.js";
import { showTerminal, terminals } from "./terminal.js";
import { reportUnsaved } from "./unsaved.js";
import { settingsWarning } from "./warning.js";

const LOST =
  "This editor is not connected to CrazyAgent, so its side panel cannot work. Press Close editor above it in CrazyAgent, then open it again.";

/** Everything that shows the agents' change sets, over one read of them. */
function changes(call: Call | undefined, state: vscode.Memento): vscode.Disposable[] {
  if (!call) return changesView(undefined);
  const sets = changeSets(call);
  return [
    sets,
    ...changesView(sets),
    ...sourceControl(call, sets, state),
    ...changeComments(call, sets),
    ...settingsWarning(sets),
  ];
}

/**
 * Starts the extension. The host's one-time key is taken before anything else is registered.
 * Input: the extension context, which owns everything made here.
 */
export function activate(context: vscode.ExtensionContext): void {
  const call = connectHost(process.env, context.secrets, () => void vscode.window.showErrorMessage(LOST));
  context.subscriptions.push(
    ...keepSettings(process.env),
    ...gitRelay(call, process.env),
    ...reportUnsaved(call),
    ...agentsView(call),
    ...contextView(),
    ...editAnywayCommand(call),
    ...terminals(call, process.env),
    ...endShells(vscode.window, (pid, signal) => process.kill(pid, signal)),
    ...changes(call, context.workspaceState),
    ...(call ? doAsked(call, new Map([["reveal", reveal], ["terminal", showTerminal(call)]])) : []),
  );
}
