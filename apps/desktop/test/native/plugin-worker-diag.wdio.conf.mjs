import { fileURLToPath } from "node:url";
import { config as base } from "../../wdio.conf.mjs";

export const config = {
  ...base,
  specs: [fileURLToPath(new URL("plugin-worker-diag.e2e.mjs", import.meta.url))],
};
