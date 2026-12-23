import { openPlugin, OFFLINE } from "../frontend/plugin.js";

export const KEYS = { component: { kind: "key_list", title: "", rows: [{ keys: "a", meaning: "b" }] } };
export const GOOD = {
  page: { root: 0, nodes: [{ component: { kind: "dialog", title: "T" }, children: [1] }, KEYS] },
  kinds: [],
};

export function fakeWorker() {
  return {
    posted: [],
    ended: 0,
    onmessage: null,
    onerror: null,
    onmessageerror: null,
    postMessage(message) {
      this.posted.push(structuredClone(message));
    },
    terminate() {
      this.ended += 1;
    },
  };
}

export function harness(extra = {}) {
  const worker = fakeWorker();
  const timers = [];
  const shown = [];
  const started = [];
  const opening = {
    title: "T",
    modifier: "Cmd",
    name: "demo",
    start: (name) => {
      started.push(name);
      return worker;
    },
    timers: {
      set: (run, ms) => timers.push({ run, ms, live: true }) - 1,
      clear: (handle) => {
        timers[handle].live = false;
      },
    },
    show: (state) => shown.push(state),
    ...extra,
  };
  const handle = openPlugin(opening, []);
  const send = (data) => worker.onmessage({ data });
  const last = () => shown[shown.length - 1];
  return { worker, timers, shown, started, handle, send, last };
}

export const rendered = (call, reply = GOOD) => ({ type: "rendered", call, reply });
export const hostCall = (id, call = 0) => ({ type: "host_call", id, call, capability: "sys.ping", input: {} });
export const settled = () => new Promise((resolve) => setImmediate(resolve));
export const offline = async () => ({ reply: OFFLINE, uncertain: false });
