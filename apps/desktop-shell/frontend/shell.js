import { blockWebMenu } from "./context-menu.js";
import { createEditorAsks } from "./editor-asks.js";
import { createEditorBox } from "./editor-box.js";
import { createFrame } from "./frame.js";
import { createLinkBar, createSession } from "./session.js";
import { createTerminalBox } from "./terminal-box.js";
import { createTerminalSettings } from "./terminal-settings.js";
import { holdWindow, readTheme } from "./theme.js";

const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

export const FOCUSED = "window.Focused";
const FOCUS_GAP_MS = 2000;

/** Feeds the focus kind when the window gets the focus, at most once in two seconds. Inputs:
 * the window, a millisecond clock and the frame's feed. Output: none. */
export function watchFocus(target, now, feed) {
  let last = -Infinity;
  target.addEventListener("focus", () => {
    const at = now();
    if (at - last < FOCUS_GAP_MS) return;
    last = at;
    feed([FOCUSED]);
  });
}

function startWorker(name) {
  return new Worker("plugin.worker.js", { type: "module", name });
}

function fail(error) {
  const node = document.createElement("p");
  node.id = "shell-error";
  node.textContent = `shell error ${error.message}`;
  document.getElementById("root").append(node);
}

async function main() {
  blockWebMenu(document);
  const root = document.getElementById("root");
  const session = createSession(window.__TAURI__.core.invoke);
  root.textContent = "";
  const top = document.createElement("div");
  top.id = "link";
  const stage = document.createElement("div");
  stage.id = "frame";
  root.append(top, stage);
  const bar = createLinkBar(document, top, session.status, session.start);
  bar.update({ state: "starting", failure: null });
  const { invoke, Channel } = window.__TAURI__.core;
  const storage = window.localStorage;
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const terminal = createTerminalSettings({ doc: document, storage, invoke, media });
  holdWindow(invoke, readTheme(storage));
  await terminal.send();
  media.addEventListener("change", () => terminal.send());
  const terminals = createTerminalBox({ window, document, invoke, Channel, input: terminal.input });
  const asks = { open: (...asked) => frame.asks.open(...asked), drop: (asker) => frame.asks.drop(asker) };
  const box = createEditorBox({ window, document, invoke, asks });
  const editor = createEditorAsks({ invoke, box, timers: window });
  const frame = createFrame({
    terminals,
    editor,
    document,
    root: stage,
    target: window,
    location: window.location,
    history: window.history,
    storage,
    terminal,
    themed: (choice) => {
      holdWindow(invoke, choice);
      terminal.send();
    },
    start: startWorker,
    timers: { set: (run, ms) => setTimeout(run, ms), clear: (timer) => clearTimeout(timer), now: () => performance.now() },
    modifier,
    session,
    onLink: bar.update,
  });
  watchFocus(window, () => performance.now(), (kinds) => {
    frame.refresh();
    frame.feed(kinds);
  });
  bar.update(await session.status());
}

if (typeof window !== "undefined") main().catch(fail);
