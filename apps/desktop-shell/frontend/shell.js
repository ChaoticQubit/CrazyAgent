import { createFrame } from "./frame.js";
import { createLinkBar, createSession } from "./session.js";
import { createTerminalBox } from "./terminal-box.js";

const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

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
  const root = document.getElementById("root");
  const session = createSession(window.__TAURI__.core.invoke);
  root.textContent = "";
  const top = document.createElement("div");
  top.id = "link";
  const stage = document.createElement("div");
  stage.id = "frame";
  root.append(top, stage);
  const bar = createLinkBar(document, top, session.status);
  bar.update({ state: "starting", failure: null });
  const { invoke, Channel } = window.__TAURI__.core;
  const terminals = createTerminalBox({ window, document, invoke, Channel });
  createFrame({
    terminals,
    document,
    root: stage,
    target: window,
    location: window.location,
    history: window.history,
    storage: window.localStorage,
    start: startWorker,
    timers: { set: (run, ms) => setTimeout(run, ms), clear: (timer) => clearTimeout(timer), now: () => performance.now() },
    modifier,
    session,
    onLink: bar.update,
  });
  bar.update(await session.status());
}

main().catch(fail);
