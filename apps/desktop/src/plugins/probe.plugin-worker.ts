import { REMOVED_GLOBALS } from "./lockdown.ts";
import { NESTED, probeReach } from "./probe-reach.ts";

/** The e2e probe after the removal step, as a plugin runs: which removed globals are still
 * reachable and what it can reach. It posts its findings once and is built only in e2e
 * mode. */
const scope = globalThis as unknown as { name: string; postMessage(message: unknown): void };
const left = REMOVED_GLOBALS.filter((name) => name in globalThis);
if (scope.name === NESTED) scope.postMessage({ probe: "nested" });
else void probeReach().then((found) => scope.postMessage({ probe: "locked", left, found }));
