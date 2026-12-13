/** How a way out of a plugin worker was refused: a security refusal (a SecurityError thrown
 * at once, or the error event a standard sends in its place), a failed fetch, a refused
 * string evaluation, or anything else, which never counts as a refusal. */
export type Refusal = "security" | "network" | "eval" | "other";

/** The error name a refusal reported by an error event carries, since the event itself
 * holds no reason. */
const REFUSAL_EVENT = "RefusalEvent";

/** The error a step rejects with when its way out fired an error event instead of throwing,
 * as the WebSocket and worker standards do on a policy refusal. Input: what fired it.
 * Output: the error. */
export function refusalEvent(what: string): Error {
  if (what.length === 0) throw new Error("a refusal event names what fired it");
  const error = new Error(`${what} error event`);
  error.name = REFUSAL_EVENT;
  return error;
}

/** The refusal class of what a step threw. Input: the thrown value. Output: the class. */
export function refusalOf(thrown: unknown): Refusal {
  if (typeof thrown !== "object" || thrown === null || !("name" in thrown)) return "other";
  const name = thrown.name;
  if (name === "SecurityError" || name === REFUSAL_EVENT) return "security";
  if (thrown instanceof TypeError) return "network";
  if (thrown instanceof EvalError) return "eval";
  return "other";
}
