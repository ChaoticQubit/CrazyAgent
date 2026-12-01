import { probeWorker } from "./probe-reach.ts";

/** The e2e probe with no removal step: what it reaches is what the worker policy alone
 * allows. Built only in e2e mode. */
probeWorker("csp", async () => ({}));
