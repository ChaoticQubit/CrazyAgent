import { openPlugin } from "./plugin.js";

const PLUGIN = "keys-help";
const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

function startWorker(name) {
  return new Worker("plugin.worker.js", { type: "module", name });
}

function draw(page, index, into) {
  const node = page.nodes[index];
  const component = node.component;
  const element = document.createElement("div");
  if (component.kind === "dialog") {
    const title = document.createElement("h1");
    title.textContent = component.title;
    element.append(title);
  } else if (component.kind === "key_list") {
    for (const row of component.rows) {
      const line = document.createElement("div");
      line.textContent = `${row.keys}  ${row.meaning}`;
      element.append(line);
    }
  } else if (component.kind === "loading" || component.kind === "load_error") {
    element.textContent = component.text;
  } else {
    throw new Error("ui_unsupported_component");
  }
  into.append(element);
  for (const child of node.children ?? []) draw(page, child, element);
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
  const view = document.createElement("div");
  view.id = "plugin-view";
  root.append(view);
  const show = (state) => {
    try {
      const page = state.kind === "drawn" ? state.reply.page : state.page;
      view.textContent = "";
      draw(page, page.root, view);
    } catch (error) {
      fail(error);
    }
  };
  openPlugin({
    title: "",
    modifier,
    name: PLUGIN,
    start: startWorker,
    timers: { set: (run, ms) => setTimeout(run, ms), clear: (handle) => clearTimeout(handle) },
    show,
  }, []);
}

main().catch(fail);
