import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { fileURLToPath } from "node:url";
import { transformSync } from "rolldown/utils";

export { COMPUTERS, HOST, eachComputer, importOn, onPlatform } from "./platform.mjs";

const sourceRoot = new URL("../src/", import.meta.url).href;
const platformQuery = /\?platform=(mac|windows|linux)$/;

registerHooks({
  resolve(specifier, context, nextResolve) {
    if (specifier.startsWith(".") && context.parentURL?.startsWith(sourceRoot)) {
      const platform = context.parentURL.match(platformQuery)?.[0] ?? "";
      if (specifier.endsWith(".svg?raw") || specifier.endsWith(".css")
        || specifier.endsWith("?worker&url")) {
        return { url: new URL(specifier, context.parentURL).href, shortCircuit: true };
      }
      for (const extension of ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]) {
        const candidate = new URL(specifier + extension, context.parentURL);
        if (extension === "" && !/\.tsx?$/.test(specifier)) continue;
        if (existsSync(candidate)) return nextResolve(candidate.href + platform, context);
      }
    }
    return nextResolve(specifier, context);
  },
  load(address, context, nextLoad) {
    if (!address.startsWith(sourceRoot)) return nextLoad(address, context);
    const url = address.replace(platformQuery, "");
    if (url.endsWith(".svg?raw")) {
      const text = readFileSync(new URL(url.slice(0, -"?raw".length)), "utf8");
      return { format: "module", source: `export default ${JSON.stringify(text)};`, shortCircuit: true };
    }
    if (url.endsWith(".css")) return { format: "module", source: "export {};", shortCircuit: true };
    if (url.endsWith("?worker&url")) {
      const file = url.slice(url.lastIndexOf("/") + 1, -"?worker&url".length);
      const name = file.replace(/\.ts$/u, "");
      const built = `/assets/${name}-nodetest.js`;
      const source = `export default ${JSON.stringify(built)};`;
      return { format: "module", source, shortCircuit: true };
    }
    if (!/\.tsx?$/.test(url)) return nextLoad(url, context);
    const result = transformSync(fileURLToPath(url), readFileSync(new URL(url), "utf8"), {
      target: "es2022",
      sourceType: "module",
      jsx: { runtime: "automatic" },
    });
    assert.deepEqual(result.errors, [], `production module did not transform: ${url}`);
    return { format: "module", source: result.code, shortCircuit: true };
  },
});
