import { REMOVED_GLOBALS } from "./lockdown.ts";
import { probeWorker } from "./probe-reach.ts";

/** The e2e probe after the removal step, as a plugin runs: which removed globals are still
 * reachable and what it can reach. Built only in e2e mode. */
const left = REMOVED_GLOBALS.filter((name) => name in globalThis);
probeWorker("locked", async () => ({ left }));
