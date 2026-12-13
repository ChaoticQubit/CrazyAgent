import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin, type UserConfig } from "vite";

/** The UI plugins built into one checked-in bundle each, by folder name below plugins/t3. */
export const UI_PLUGINS = ["keys-help"] as const;

/** The Vite library-mode build of one UI plugin: its `src/plugin.ts` into one unminified ES
 * module `plugin.js` with no comments, so its bytes name no build folder, and no other
 * file. Inputs: the plugin's folder name and the folder to write into, by default its
 * checked-in `dist`. Output: the config. */
export function pluginBuild(name: (typeof UI_PLUGINS)[number], outDir?: string): UserConfig {
  const root = fileURLToPath(new URL(`../../plugins/t3/${name}/`, import.meta.url));
  if (!UI_PLUGINS.includes(name)) throw new Error(`not a UI plugin: ${name}`);
  return {
    root,
    publicDir: false,
    logLevel: "warn",
    build: {
      target: "es2022",
      minify: false,
      sourcemap: false,
      reportCompressedSize: false,
      emptyOutDir: true,
      outDir: outDir ?? `${root}dist`,
      lib: { entry: `${root}src/plugin.ts`, formats: ["es"], fileName: () => "plugin.js" },
      rolldownOptions: { output: { comments: false } },
    },
    plugins: [withoutRegions()],
  };
}

/** The region marker lines rolldown writes around each module, which name its path from the
 * folder the build ran in. */
const REGION_LINE = /^\/\/#(?:end)?region\b.*\n/gmu;

/** A build step that removes the region marker lines from every output chunk, so the bundle's
 * bytes are the same from any build folder. Output: the plugin. */
function withoutRegions(): Plugin {
  return {
    name: "crazyagent-without-regions",
    generateBundle(_options, bundle) {
      for (const output of Object.values(bundle)) {
        if (output.type !== "chunk") continue;
        output.code = output.code.replace(REGION_LINE, "");
        if (output.code.includes("//#region")) throw new Error("a region line is left");
      }
    },
  };
}

export default defineConfig(pluginBuild("keys-help"));
