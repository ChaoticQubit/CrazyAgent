import { probeWorker, servedPolicy } from "./probe-reach.ts";

/** The e2e control: the same probe in a file the worker matcher does not accept, so it runs
 * without the worker policy. It must reach where the policy refuses, and it reads the
 * policy the CSP probe is served with. Built only in e2e mode. */
probeWorker("control", async (start) => ({
  own_policy: await servedPolicy(globalThis.location.href),
  probe_policy: start.policy_of === undefined ? "not asked" : await servedPolicy(start.policy_of),
}));
