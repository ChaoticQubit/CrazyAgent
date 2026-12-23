import { createFrame } from "./frame.js";
import { createSession } from "./session.js";

const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

function startWorker(name) {
  return new Worker("plugin.worker.js", { type: "module", name });
}

function line(id, text) {
  const node = document.createElement("p");
  node.id = id;
  node.textContent = text;
  return node;
}

function fail(error) {
  document.getElementById("root").append(line("shell-error", `shell error ${error.message}`));
}

async function main() {
  const root = document.getElementById("root");
  const session = createSession(window.__TAURI__.core.invoke);
  const status = await session.status();
  root.textContent = "";
  root.append(line("host-link", status.connected ? "host connected" : "host not connected"));
  if (status.failure !== null) root.append(line("host-failure", status.failure));
  const stage = document.createElement("div");
  stage.id = "frame";
  root.append(stage);
  createFrame({
    document,
    root: stage,
    target: window,
    location: window.location,
    history: window.history,
    storage: window.localStorage,
    start: startWorker,
    timers: { set: (run, ms) => setTimeout(run, ms), clear: (timer) => clearTimeout(timer) },
    modifier,
    session,
  });
}

main().catch(fail);
