import control from "./control.worker.ts?worker&url";
import csp from "./csp-probe.plugin-worker.ts?worker&url";
import locked from "./probe.plugin-worker.ts?worker&url";

/** The built URLs of the e2e probe workers and their no-policy control. Reached only from an
 * e2e build. */
export const PROBES = Object.freeze({ csp, locked, control });
