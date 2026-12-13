import { checkInput, checkReply, PAGE_MAIN } from "./sdk/ui.js";

const WORKER_FILE = "keys-help.worker.js";
const PLUGIN_WALL_MS_MAX = 2000;
const CALL = 0;
const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

function renderInWorker(input) {
  return new Promise((resolve, reject) => {
    const refused = checkInput(input);
    if (refused !== null) return reject(new Error(refused));
    const worker = new Worker(WORKER_FILE, { type: "module" });
    const end = (settle, value) => {
      clearTimeout(timer);
      worker.onmessage = null;
      worker.onerror = null;
      worker.onmessageerror = null;
      worker.terminate();
      settle(value);
    };
    const timer = setTimeout(() => end(reject, new Error("ui_plugin_time")), PLUGIN_WALL_MS_MAX);
    worker.onerror = () => end(reject, new Error("ui_plugin_failed"));
    worker.onmessageerror = () => end(reject, new Error("ui_plugin_message"));
    worker.onmessage = (event) => {
      const message = event.data;
      const named = message !== null && typeof message === "object" && message.call === CALL;
      if (!named || message.type !== "rendered") {
        return end(reject, new Error("ui_plugin_message"));
      }
      const verdict = checkReply(message.reply);
      if (!verdict.ok) return end(reject, new Error(verdict.code));
      end(resolve, verdict.reply.page);
    };
    worker.postMessage({ type: "render", call: CALL, input });
  });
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
  } else {
    throw new Error("ui_unsupported_component");
  }
  into.append(element);
  for (const child of node.children ?? []) draw(page, child, element);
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
  const page = await renderInWorker({
    client: "desktop",
    keys: [],
    arrows: { left: "←", right: "→", up: "↑", down: "↓" },
    modifier,
    page: PAGE_MAIN,
    target: { kind: "none" },
  });
  draw(page, page.root, root);
}

main().catch((error) => {
  const failed = document.createElement("p");
  failed.id = "shell-error";
  failed.textContent = `shell error ${error.message}`;
  document.getElementById("root").append(failed);
});
