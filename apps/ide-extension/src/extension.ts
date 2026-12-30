import * as vscode from "vscode";
import { agentsView } from "./agents.js";
import { doAsked } from "./asked.js";
import { contextView } from "./context.js";
import { editAnywayCommand } from "./readonly.js";
import { reveal } from "./reveal.js";
import { connectHost } from "./session.js";
import { keepSettings } from "./settings.js";
import { showTerminal, terminals } from "./terminal.js";
import { reportUnsaved } from "./unsaved.js";

const LOST =
  "This editor is not connected to CrazyAgent, so its side panel cannot work. Press Close editor above it in CrazyAgent, then open it again.";

/**
 * Starts the extension. The host's one-time key is taken before anything else is registered.
 * Input: the extension context, which owns everything made here.
 */
export function activate(context: vscode.ExtensionContext): void {
  const call = connectHost(process.env, context.secrets, () => void vscode.window.showErrorMessage(LOST));
  context.subscriptions.push(
    ...keepSettings(process.env),
    ...reportUnsaved(call),
    ...agentsView(call),
    ...contextView(),
    ...editAnywayCommand(call),
    ...terminals(call, process.env),
    ...(call ? doAsked(call, new Map([["reveal", reveal], ["terminal", showTerminal(call)]])) : []),
  );
}
