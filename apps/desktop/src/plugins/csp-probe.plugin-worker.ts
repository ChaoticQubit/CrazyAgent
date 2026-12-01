import { NESTED, probeReach } from "./probe-reach.ts";

/** The e2e probe with no removal step: what it reaches is what the worker CSP alone
 * allows. It posts its findings once and is built only in e2e mode. */
const scope = globalThis as unknown as { name: string; postMessage(message: unknown): void };
if (scope.name === NESTED) scope.postMessage({ probe: "nested" });
else void probeReach().then((found) => scope.postMessage({ probe: "csp", found }));
