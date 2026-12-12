import { render } from "./keys-help.js";

const modifier = navigator.platform.startsWith("Mac") ? "Cmd" : "Ctrl";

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
    element.textContent = `[unsupported ${component.kind}]`;
  }
  into.append(element);
  for (const child of node.children ?? []) draw(page, child, element);
}

async function main() {
  const root = document.getElementById("root");
  const connected = await window.__TAURI__.core.invoke("shell_status");
  const reply = await render({}, {
    client: "desktop",
    keys: [],
    arrows: { left: "←", right: "→", up: "↑", down: "↓" },
    modifier,
  });
  root.textContent = "";
  const link = document.createElement("p");
  link.id = "host-link";
  link.textContent = connected ? "host connected" : "host not connected";
  root.append(link);
  draw(reply.page, reply.page.root, root);
}

main().catch((error) => {
  document.getElementById("root").textContent = `shell error ${error.message}`;
});
