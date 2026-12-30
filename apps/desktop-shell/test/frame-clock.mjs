/** Timers that run only when a test fires them, by the wait they were armed with. */
export function clock() {
  const armed = [];
  return {
    set: (run, ms) => armed.push({ run, ms, live: true }) - 1,
    clear: (at) => { if (armed[at]) armed[at].live = false; },
    fire(ms) {
      const due = armed.filter((timer) => timer.live && timer.ms === ms);
      for (const timer of due) timer.live = false;
      return Promise.all(due.map((timer) => timer.run()));
    },
    waiting: (ms) => armed.filter((timer) => timer.live && timer.ms === ms).length,
  };
}

export const tick = () => new Promise((resolve) => setImmediate(resolve));
