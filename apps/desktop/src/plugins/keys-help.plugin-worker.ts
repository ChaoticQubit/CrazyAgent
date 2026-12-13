import "./lockdown.ts";
import { serve } from "./runtime.ts";
import * as keysHelp from "../../../../plugins/t3/keys-help/dist/plugin.js";

serve(keysHelp, globalThis as unknown as Parameters<typeof serve>[1]);
