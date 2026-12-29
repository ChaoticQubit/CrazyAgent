const UNREACHED = Object.freeze({
  reply: Object.freeze({ refused: Object.freeze({ kind: "failed", code: "sdk_transport_failed" }) }),
  uncertain: false,
});

/** The page's one way to the shell's session, which holds the capability and every session id.
 * Input: Tauri's invoke. Output: status for the link, start for the engine, answer for one plugin host call, close
 * for a plugin's waiting calls and, on release, its session, pull for the event feed and settle
 * for the owner's answer to one held call and switches for the app's plugins with their states. A release numbers the plugin's next page, so the shell
 * never applies a late release to a page opened after it. */
export function createSession(invoke) {
  const pages = new Map();
  const pageOf = (plugin) => pages.get(plugin) ?? 0;
  return Object.freeze({
    status: () => invoke("shell_status"),
    start: () => invoke("engine_start").catch(() => undefined),
    answer: (plugin, phase, call) => invoke("host_call", {
      plugin, phase, capability: call.capability, input: call.input, page: pageOf(plugin),
    }).catch(() => UNREACHED),
    close: (plugin, release) => {
      const page = pageOf(plugin);
      if (release) pages.set(plugin, page + 1);
      return invoke("session_close", { plugin, release, page }).catch(() => undefined);
    },
    switches: () => invoke("host_call", {
      plugin: "settings-ui", phase: "render", capability: "settings.plugins", input: { after: null }, page: pageOf("settings-ui"),
    }).then((answer) => answer.reply.ok?.plugins).catch(() => undefined),
    pull: (watches) => invoke("session_feed", { watches }),
    choose: (ticket) => invoke("owner_choose", { ticket }).catch(() => ({ failed: "folder_dialog_failed" })),
    settle: (ticket, approve, key) => invoke("owner_answer", { ticket, approve, key }).catch(() => UNREACHED),
  });
}

const LINES = Object.freeze({
  starting: "Connecting to the app's background service.",
  connected: "",
  host_failed: "The engine is not running. It did not start.",
  host_stopped: "The engine is not running. It stopped.",
  host_silent: "The engine is not answering. It may have stopped.",
  host_restarting: "The engine is restarting.",
  host_leaving: "The old engine is still finishing. A new one starts as soon as it has ended.",
  host_starting: "Starting the engine.",
  refused: "The background service did not let this window in. Quit CrazyAgent and open it again.",
  wire_mismatch: "This window and its background service are from different builds. Quit CrazyAgent and open it again.",
});

const STARTABLE = Object.freeze(["host_failed", "host_stopped", "host_silent"]);

/** The window's line about its host, with a button that starts the engine while none answers and
 * one that checks again while it is silent. Only a trusted click acts, one check at a time.
 * Inputs: the document, the element to draw in, check, which resolves to the link, and start,
 * which asks for the engine. Output: update, which draws a link. */
export function createLinkBar(doc, root, check, start) {
  const make = (tag, id) => {
    const node = doc.createElement(tag);
    node.id = id;
    return node;
  };
  const line = make("p", "host-link");
  const failure = make("p", "host-failure");
  const press = (id, words) => {
    const button = make("button", id);
    button.className = "btn";
    button.textContent = words;
    button.setAttribute("type", "button");
    return button;
  };
  const begin = press("host-start", "Start the engine");
  const again = press("host-recheck", "Check again");
  line.setAttribute("role", "status");
  let checking = false;
  const place = (node, wanted) => {
    if (wanted && node.parentNode !== root) root.append(node);
    if (!wanted && node.parentNode === root) root.removeChild(node);
  };
  const update = (link) => {
    const text = LINES[link.state];
    if (line.textContent !== text) line.textContent = text;
    if (text !== "" && line.parentNode !== root) root.insertBefore(line, root.childNodes[0] ?? null);
    if (text === "" && line.parentNode === root) root.removeChild(line);
    failure.textContent = link.failure ?? "";
    place(failure, (link.failure ?? null) !== null);
    place(begin, STARTABLE.includes(link.state));
    place(again, link.state === "host_silent");
  };
  begin.addEventListener("click", (event) => {
    if (event.isTrusted !== true) return;
    update({ state: "host_starting", failure: null });
    start();
  });
  again.addEventListener("click", (event) => {
    if (event.isTrusted !== true || checking) return;
    checking = true;
    check().then(update).finally(() => { checking = false; });
  });
  return Object.freeze({ update });
}
