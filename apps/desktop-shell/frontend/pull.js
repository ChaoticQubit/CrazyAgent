export const PULL_MS = 500;

/** Pulls the event feed, one pull at a time, the next one armed when the last ends. A pull the
 * shell refused changes nothing. Inputs: the session, the timers, watches, which gives what to
 * watch, and apply, which takes one answer. */
export function startPulls({ session, timers, watches, apply }) {
  async function pull() {
    const watched = watches();
    try {
      apply(await session.pull(watched));
    } catch {
      return;
    } finally {
      timers.set(pull, PULL_MS);
    }
  }

  if (session?.pull) timers.set(pull, PULL_MS);
}
