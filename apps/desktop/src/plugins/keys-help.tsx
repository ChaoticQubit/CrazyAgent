import { useEffect, useState } from "react";
import { openLink } from "../api-projects";
import { PageView } from "../render/page";
import { isMac, shortcutKey } from "../ui/keys";
import keysHelpWorker from "./keys-help.plugin-worker.ts?worker&url";
import { openPlugin, type Opening, type PluginState } from "./host.ts";

/** The keys help plugin's title, which its loading and load error pages show. */
export const KEYS_HELP_TITLE = "Keyboard shortcuts";

/** How the app opens the keys help: its built worker as a module worker, the window's timers,
 * and the shortcut key this platform names. Input: where its state goes. Output: the
 * opening. */
export function keysHelpOpening(show: (state: PluginState) => void): Opening {
  return {
    title: KEYS_HELP_TITLE,
    url: keysHelpWorker,
    start: (url) => new Worker(url, { type: "module", name: "keys-help" }),
    timers: {
      set: (run, ms) => setTimeout(run, ms),
      clear: (handle) => clearTimeout(handle as number),
    },
    dev: import.meta.env.DEV,
    modifier: isMac() ? "Cmd" : "Ctrl",
    show,
  };
}

/** The page a plugin state draws: its reply's page once drawn, else its loading or load error
 * page. Input: the state. Output: the page. */
export function statePage(state: PluginState) {
  return state.kind === "drawn" ? state.reply.page : state.page;
}

/** The keys help, drawn by the bundled keys help plugin while open: it starts the plugin on
 * open and ends it on close. It reads nothing from the engine, so it draws with the engine
 * down. Inputs: whether it is open, the close callback and, for rows, the opening. */
export function KeysHelp({ open, onClose, opening = keysHelpOpening }: {
  open: boolean;
  onClose: () => void;
  opening?: (show: (state: PluginState) => void) => Opening;
}) {
  const [state, setState] = useState<PluginState | null>(null);
  useEffect(() => {
    if (!open) return undefined;
    const handle = openPlugin(opening(setState), []);
    return () => {
      handle.close();
      setState(null);
    };
  }, [open, opening]);
  if (!open || state === null) return null;
  const host = { act() {}, close: onClose, retry() {}, open(href: string) { void openLink(href); } };
  return <PageView page={statePage(state)} host={host} />;
}

/** The keys help for any app screen, the engine-down screens included: Cmd+/ (Ctrl+/ on
 * Windows and Linux) opens it and its close button or Esc closes it. Output: the keys help,
 * closed until asked for. */
export function KeysHelpLayer() {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!shortcutKey(event) || event.key !== "/") return;
      event.preventDefault();
      setOpen(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
  return <KeysHelp open={open} onClose={() => setOpen(false)} />;
}
