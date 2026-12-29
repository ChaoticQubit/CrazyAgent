import type { Host } from "../../../../crates/sdk/ts/src/core.ts";
import { reply } from "../../../../crates/sdk/ts/src/page_kit.ts";
import type { RenderInput, RenderReply } from "../../../../crates/sdk/ts/src/ui.ts";
import { change as switchPlugins, draw as drawPlugins, forget as forgetPlugins } from "./app_plugins.ts";
import { change as changeHome, draw as drawHome, end as endMove, forget as forgetHome } from "./home.ts";
import { draw as drawNotify, forget as forgetNotify, save as saveNotifications } from "./notify.ts";
import { draw as drawProfile, forget as forgetProfile, save as saveProfile, showGuide } from "./profile.ts";
import { draw as drawQuitting, forget as forgetQuitting, save as saveQuitting } from "./quitting.ts";
import { draw as drawSandbox, forget as forgetSandbox, save as saveSandbox } from "./sandbox.ts";
import { draw as drawService, fix as repairService, forget as forgetService } from "./service.ts";
import {
  change as changeChannel, check as checkUpdates, draw as drawUpdates, forget as forgetUpdates,
  install as installUpdate, linkTerminal, restart as restartApp, restartEngine } from "./updates.ts";

const PAGES = { notify: drawNotify, quit: drawQuitting, sandbox: drawSandbox, updates: drawUpdates, service: drawService, home: drawHome, profile: drawProfile, plugins: drawPlugins } as const;

/** Draws the Settings page the placement names; an unknown page is Quitting. Inputs: the bound
 * host and the render input. Output: the reply. */
export async function render(host: Host, input: RenderInput): Promise<RenderReply> {
  const page = Object.hasOwn(PAGES, input.page) ? PAGES[input.page as keyof typeof PAGES] : drawQuitting;
  return reply(await page(host), page === drawUpdates ? ["update.progress"] : []);
}

/** Runs a page's write; "retry" changes nothing and the redraw reads again. Inputs: the bound
 * host and the action. Output: none. */
export async function act(host: Host, action: { readonly id: string; readonly inputs: Readonly<Record<string, string>> }): Promise<void> {
  if (action.id === "quit:save") await saveQuitting(host, action.inputs);
  if (action.id.startsWith("notify:save:")) await saveNotifications(host, action.inputs);
  else if (action.id === "profile:save") await saveProfile(host, action.inputs);
  else if (action.id.startsWith("plugins:")) await switchPlugins(host, action.id);
  else if (action.id === "sandbox:save") await saveSandbox(host, action.inputs);
  else if (action.id === "profile:guide") await showGuide(host);
  else if (action.id === "updates:check") await checkUpdates(host);
  else if (action.id === "updates:channel") await changeChannel(host, action.inputs);
  else if (action.id === "updates:install") await installUpdate(host);
  else if (action.id === "updates:restart") await restartApp(host);
  else if (action.id === "updates:restart_engine") await restartEngine(host);
  else if (action.id === "updates:cli") await linkTerminal(host);
  else if (action.id === "service:repair") await repairService(host);
  else if (action.id === "home:set") await changeHome(host, false);
  else if (action.id === "home:move") await changeHome(host, true);
  else if (action.id === "home:finish") await endMove(host, true);
  else if (action.id === "home:undo") await endMove(host, false);
  else if (action.id === "retry") [forgetNotify, forgetQuitting, forgetSandbox, forgetService, forgetUpdates, forgetHome, forgetProfile, forgetPlugins].forEach((forget) => forget());
}
