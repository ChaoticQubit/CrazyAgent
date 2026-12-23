const UNREACHED = Object.freeze({
  reply: Object.freeze({ refused: Object.freeze({ kind: "failed", code: "sdk_transport_failed" }) }),
  uncertain: false,
});

/** The page's one way to the shell's session, which holds the capability and every session id.
 * Input: Tauri's invoke. Output: status for the link, answer for one plugin host call, close
 * for a plugin's waiting calls and, on release, its session, and pull for the event feed. */
export function createSession(invoke) {
  return Object.freeze({
    status: () => invoke("shell_status"),
    answer: (plugin, phase, call) => invoke("host_call", {
      plugin, phase, capability: call.capability, input: call.input,
    }).catch(() => UNREACHED),
    close: (plugin, release) => invoke("session_close", { plugin, release }).catch(() => undefined),
    pull: (watches) => invoke("session_feed", { watches }),
  });
}
