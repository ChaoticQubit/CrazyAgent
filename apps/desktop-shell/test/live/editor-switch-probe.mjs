/** Run in the app's page: keeps the time of each step of a switch back to the editor, counted
 * from the last `mark`: the hash change, the editor box in the page, each frame, each message to
 * and from a plugin's worker and each command to the shell. */
function record() {
  const probe = { began: 0, steps: [], box: null };
  const note = (name) => probe.steps.push([name, performance.now() - probe.began]);
  probe.mark = () => {
    probe.began = performance.now();
    probe.steps = [];
    probe.box = null;
  };
  window.addEventListener("hashchange", () => note("hash"), true);
  new MutationObserver(() => {
    const box = document.querySelector('[data-plugin="ide-ui"] section.editor-box');
    if (box === null || probe.box === box) return;
    probe.box = box;
    note("box");
  }).observe(document.body, { subtree: true, childList: true });
  const frame = window.requestAnimationFrame.bind(window);
  window.requestAnimationFrame = (run) => frame((at) => {
    note("frame");
    run(at);
  });
  const heard = new WeakSet();
  const post = Worker.prototype.postMessage;
  Worker.prototype.postMessage = function (...sent) {
    if (!heard.has(this)) this.addEventListener("message", () => note("worker<"));
    heard.add(this);
    note("worker>");
    return post.apply(this, sent);
  };
  const fetched = window.fetch.bind(window);
  window.fetch = async (input, init) => {
    const found = /^ipc:\/\/localhost\/([^?]+)/u.exec(String(input));
    if (found === null) return fetched(input, init);
    const name = decodeURIComponent(found[1]);
    note(`${name}>`);
    try {
      return await fetched(input, init);
    } finally {
      note(`${name}<`);
    }
  };
  window.switchProbe = probe;
}

/** Starts keeping the times in the page of `app`. */
export const probeSwitches = (app) => app.page(`(${record})(); return null`);

/** The script that switches to `hash` with the clock started. */
export const marked = (hash) => `window.switchProbe.mark(); location.hash = ${JSON.stringify(hash)}`;

/** The steps of the last switch as one line of `name ms`. */
export const steps = (app) => app.page(
  `return window.switchProbe.steps.map(([name, ms]) => name + " " + ms.toFixed(1)).join(", ")`,
);
