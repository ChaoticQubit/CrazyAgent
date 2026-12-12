import { createMount } from "./mount.js";
import { openPlugin } from "./plugin.js";
import { view } from "./view.js";

const PLUGIN = "keys-help";
const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

function startWorker(name) {
  return new Worker("plugin.worker.js", { type: "module", name });
}

function fail(error) {
  const failed = document.createElement("p");
  failed.id = "shell-error";
  failed.textContent = `shell error ${error.message}`;
  document.getElementById("root").append(failed);
}

async function main() {
  const root = document.getElementById("root");
  const status = await window.__TAURI__.core.invoke("shell_status");
  root.textContent = "";
  const link = document.createElement("p");
  link.id = "host-link";
  link.textContent = status.connected ? "host connected" : "host not connected";
  root.append(link);
  if (status.failure !== null) {
    const failure = document.createElement("p");
    failure.id = "host-failure";
    failure.textContent = status.failure;
    root.append(failure);
  }
  const stage = document.createElement("div");
  stage.id = "plugin-view";
  root.append(stage);
  let handle = null;
  const mount = createMount(document, stage, {
    retry: () => reopen(),
    act: (id, inputs) => handle?.act(id, inputs),
  });
  const show = (state) => {
    try {
      const page = state.kind === "drawn" ? state.reply.page : state.page;
      mount.update(view(page));
    } catch (error) {
      fail(error);
    }
  };
  const reopen = () => {
    handle?.close();
    handle = openPlugin({
      title: "",
      modifier,
      name: PLUGIN,
      start: startWorker,
      timers: { set: (run, ms) => setTimeout(run, ms), clear: (timer) => clearTimeout(timer) },
      show,
    }, []);
  };
  reopen();
}

main().catch(fail);
