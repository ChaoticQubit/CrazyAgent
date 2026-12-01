import csp from "./csp-probe.plugin-worker.ts?worker&url";
import control from "./diag-control.worker.ts?worker&url";
import diag from "./diag.plugin-worker.ts?worker&url";
import locked from "./probe.plugin-worker.ts?worker&url";

/** The built URLs of the e2e probe and diagnostic workers. Reached only from an e2e build. */
export const PROBES = Object.freeze({ csp, locked, diag, control });
