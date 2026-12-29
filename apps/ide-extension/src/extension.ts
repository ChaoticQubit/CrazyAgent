import * as vscode from "vscode";
import { agentsView } from "./agents.js";
import { contextView } from "./context.js";
import { connectHost } from "./session.js";
import { holdSettings } from "./settings.js";

const LOST =
  "CrazyAgent is not connected to this editor: its one-time key could not be used. Another extension may have taken it. Open the IDE again from CrazyAgent; if this comes back, do not trust the extensions you approved for this project.";

/**
 * Starts the extension. The host's one-time key is taken before anything else is registered.
 * Input: the extension context, which owns everything made here.
 */
export function activate(context: vscode.ExtensionContext): void {
  const call = connectHost(process.env, context.secrets, () => void vscode.window.showErrorMessage(LOST));
  context.subscriptions.push(...holdSettings(process.env), ...agentsView(call), ...contextView());
}
