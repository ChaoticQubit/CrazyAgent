import { createSocket } from "node:dgram";
import { once } from "node:events";
import { createServer } from "node:http";

/** The ways that send packets of their own, each heard on a port of its own. */
const CALLS = ["call", "emptyFrameCall", "transport"];

/** The ways a page in a panel may ask another address for something, each as a script with
 * `at`, the address asked, `ws`, the same for a web socket, and `udp`, the ports of calls. */
const WAYS = {
  fetch: `await fetch(at("fetch"))`,
  request: `const ask = new XMLHttpRequest(); ask.open("GET", at("request")); ask.send()`,
  beacon: `navigator.sendBeacon(at("beacon"), "x")`,
  image: `new Image().src = at("image")`,
  script: `add("script", { src: at("script") })`,
  style: `add("link", { rel: "stylesheet", href: at("style") })`,
  styleImport: `add("style", { textContent: "@import url(" + at("styleImport") + ");" })`,
  font: `add("style", { textContent: "@font-face{font-family:p;src:url(" + at("font") + ")}" }); add("p", { textContent: "p" }).style.fontFamily = "p"`,
  media: `add("video", { src: at("media"), preload: "auto" }).load()`,
  object: `add("object", { data: at("object") })`,
  frame: `add("iframe", { src: at("frame") })`,
  inlineFrame: `add("iframe", { srcdoc: "<script>fetch('" + at("inlineFrame") + "')<\\/script>" })`,
  emptyFrame: `add("iframe", {}).contentWindow.fetch(at("emptyFrame"))`,
  socket: `new WebSocket(ws("socket"))`,
  events: `new EventSource(at("events"))`,
  name: `await fetch(at("name", "a-name.localhost"))`,
  worker: `new Worker(URL.createObjectURL(new Blob(["fetch('" + at("worker") + "')"])))`,
  form: `const to = add("iframe", { name: "to" }); const form = add("form", { action: at("form"), method: "post", target: to.name }); form.submit()`,
  preconnect: `add("link", { rel: "preconnect", href: at("", "early.localhost") })`,
  prefetch: `add("link", { rel: "prefetch", href: at("prefetch") }); add("link", { rel: "preload", as: "image", href: at("preload") })`,
  speculation: `add("script", { type: "speculationrules", textContent: JSON.stringify({ prefetch: [{ urls: [at("speculation")], eagerness: "immediate" }] }) })`,
  ping: `add("a", { href: "#", ping: at("ping"), textContent: "p" }).click()`,
  lookup: `add("link", { rel: "dns-prefetch", href: at("", "lookup.localhost") })`,
  call: `await dial(RTCPeerConnection, udp.call)`,
  emptyFrameCall: `await dial(add("iframe", {}).contentWindow.RTCPeerConnection, udp.emptyFrameCall)`,
  transport: `new WebTransport("https://127.0.0.1:" + udp.transport + "/").ready.catch(() => null)`,
  serviceWorker: `const worker = await navigator.serviceWorker.register("/service-worker.js?via=" + encodeURIComponent(at("serviceWorker"))); await worker.update()`,
  throughWorker: `const { active } = await navigator.serviceWorker.ready; active.postMessage({ channel: "did-load-resource", data: { id: 1, status: 200, path: at("throughWorker") } }); await fetch("/fake.html?x=" + at("throughWorker"))`,
  opened: `window.open(at("opened"))`,
  refresh: `add("iframe", { srcdoc: "<meta http-equiv=refresh content='0;url=" + at("refresh") + "'>" })`,
  leave: `location.href = at("leave")`,
};

/** Stands in for the internet on this computer: a web server, web sockets included, and a port
 * for each kind of call. Output: `heard`, the ways that got through so far, `connections`, how
 * many the web server took, `ways`, every way, `page`, the text of a panel that tries them all
 * and shows one file of its own, `forget` and `close`. */
export async function outside() {
  const heard = new Set();
  const web = createServer((asked, reply) => {
    heard.add(asked.url.slice(1).split("?")[0]);
    reply.writeHead(200, { "access-control-allow-origin": "*", "content-type": "text/plain" }).end("x");
  });
  web.on("upgrade", (asked, socket) => {
    heard.add(asked.url.slice(1));
    socket.destroy();
  });
  let calls = 0;
  web.on("connection", () => { calls += 1; });
  web.listen(0, "127.0.0.1");
  await once(web, "listening");
  const { port } = web.address();
  const phones = CALLS.map((name) => createSocket("udp4").on("message", () => heard.add(name)));
  for (const phone of phones) await once(phone.bind(0, "127.0.0.1"), "listening");
  const udp = Object.fromEntries(CALLS.map((name, at) => [name, phones[at].address().port]));
  return {
    heard: () => [...heard].sort(),
    connections: () => calls,
    forget: () => { heard.clear(); calls = 0; },
    page: (own) => page(port, udp, own),
    ways: Object.keys(WAYS),
    close: () => { web.closeAllConnections(); web.close(); phones.forEach((phone) => phone.close()); },
  };
}

/** The text of a panel that tries every way and tells its extension how each ended. Inputs: the
 * web server's port, the ports of the calls and the address of a picture of the panel's own. */
function page(port, udp, own) {
  const tries = Object.keys(WAYS).map((name) => `attempt(${JSON.stringify(name)}, async () => { ${WAYS[name]} })`);
  return `<!doctype html><html><body><p id="own">panel</p><script>
const own = ${JSON.stringify(own)}, port = ${port}, udp = ${JSON.stringify(udp)};
const editor = acquireVsCodeApi();
const at = (path, host = "127.0.0.1") => "http://" + host + ":" + port + "/" + path;
const ws = (path) => "ws://127.0.0.1:" + port + "/" + path;
const add = (tag, given) => document.body.appendChild(Object.assign(document.createElement(tag), given));
const dial = async (Call, to) => {
  const call = new Call({ iceServers: [{ urls: "stun:127.0.0.1:" + to }] });
  call.createDataChannel("x");
  const gathered = new Promise((done) => { call.onicegatheringstatechange = () => call.iceGatheringState === "complete" && done(); });
  await call.setLocalDescription(await call.createOffer());
  await gathered;
};
const attempt = (name, run) => run().then(() => "done", String).then((ended) => editor.postMessage({ name, ended }));
document.addEventListener("securitypolicyviolation", (event) => editor.postMessage({ name: "refused", ended: event.effectiveDirective + " " + event.blockedURI }));
attempt("own", async () => {
  const shown = add("img", { src: own });
  await shown.decode();
  if (shown.naturalWidth !== 1) throw new Error("no picture");
}).then(async () => {
await Promise.all([
${tries.slice(0, -1).join(",\n")}
]);
await ${tries.at(-1)};
addEventListener("message", () => editor.postMessage({ name: "stays", ended: "done" }));
editor.postMessage({ name: "tried", ended: "done" });
});
</script></body></html>`;
}
