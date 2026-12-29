import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

export const PLUGINS_DIR = fileURLToPath(new URL("../../../plugins/t3/", import.meta.url));
const IMPORT = /^import\s*(?:\{([^}]*)\}\s*from\s*)?"([^"]+)";?[ \t]*$/gmu;
const DECLARED = /^export\s+(?=(?:async\s+)?(?:function\*?|const|let|class)\s+([A-Za-z_$][\w$]*))/gmu;
const LISTED = /^export\s*\{([^}]*)\};?[ \t]*$/gmu;
const DOCSTRING = /^[ \t]*\/\*\*[\s\S]*?\*\/[ \t]*\n/gmu;
const LINE_COMMENT = /^[ \t]*\/\/.*\n/gmu;

/** The UI plugins: every folder below plugins/t3 that has a `src/plugin.ts`. Output: names. */
export function pluginNames() {
  const holdsPlugin = (name) => existsSync(join(PLUGINS_DIR, name, "src/plugin.ts"));
  const entries = readdirSync(PLUGINS_DIR, { withFileTypes: true });
  const folders = entries.filter((entry) => entry.isDirectory()).map((entry) => entry.name);
  return folders.filter(holdsPlugin).sort();
}

/** The `{a, b as c}` names of an import or export list, as `[source, local]` pairs. */
function names(list) {
  return (list ?? "").split(",").map((part) => part.trim()).filter((part) => part !== "")
    .map((part) => part.split(/\s+as\s+/u))
    .map(([source, local]) => [source, local ?? source]);
}

/** One module's JavaScript with its imports and export words taken out, plus what it imports
 * and exports. Input: the file. Output: the parts. */
function read(file) {
  const stripped = stripTypeScriptTypes(readFileSync(file, "utf8"), { mode: "strip" })
    .replace(DOCSTRING, "")
    .replace(LINE_COMMENT, "");
  const imports = [];
  const exports = [];
  let body = stripped.replace(IMPORT, (_, list, from) => {
    if (!from.startsWith(".")) throw new Error(`${file} imports ${from}, only relative files bundle`);
    imports.push({ from: resolve(dirname(file), from), names: names(list) });
    return "";
  });
  if (/^export\s+let\b/mu.test(body)) throw new Error(`${file} exports a let, which importers would hold as a copy`);
  body = body.replace(DECLARED, (_, name) => {
    exports.push([name, name]);
    return "";
  });
  body = body.replace(LISTED, (_, list) => {
    for (const [local, name] of names(list)) exports.push([local, name]);
    return "";
  });
  if (/^(?:import|export)\b/mu.test(body)) throw new Error(`${file} has an import or export the bundler does not read`);
  const lines = body.split("\n").map((line) => line.trimEnd());
  const text = lines.join("\n").replace(/\n{3,}/gu, "\n\n").replace(/^\n+|\n+$/gu, "");
  return { imports, exports, text };
}

/** Bundles one entry module and everything it imports by relative path into one ES module with
 * no import. Each imported file runs in its own function scope, so two files may use one name.
 * A cycle, a missing export or invalid output throws. Input: the entry file. Output: the text. */
export function bundle(entry) {
  const done = new Map();
  const open = new Set();
  const chunks = [];
  const binds = (imports, file) => imports.flatMap(({ from, names: wanted }) => {
    const target = visit(from);
    for (const [source] of wanted) {
      if (!target.exports.has(source)) throw new Error(`${file} imports ${source}, which ${from} does not export`);
    }
    if (wanted.length === 0) return [];
    const list = wanted.map(([source, local]) => (source === local ? source : `${source}: ${local}`));
    return [`const { ${list.join(", ")} } = ${target.id};`];
  });
  function visit(file) {
    const held = done.get(file);
    if (held !== undefined) return held;
    if (open.has(file)) throw new Error(`an import cycle through ${file}`);
    open.add(file);
    const module = read(file);
    const head = binds(module.imports, file);
    open.delete(file);
    const id = `__m${done.size}`;
    const out = module.exports.map(([local, name]) => (local === name ? name : `${name}: ${local}`));
    chunks.push([`const ${id} = (() => {`, ...head, module.text, `return { ${out.join(", ")} };`, "})();"].join("\n"));
    const result = { id, exports: new Set(module.exports.map(([, name]) => name)) };
    done.set(file, result);
    return result;
  }
  const module = read(entry);
  const head = binds(module.imports, entry);
  const out = module.exports.map(([local, name]) => (local === name ? name : `${local} as ${name}`));
  const text = `${[...chunks, head.join("\n"), module.text, `export { ${out.join(", ")} };`]
    .filter((part) => part !== "").join("\n\n")}\n`;
  const checked = spawnSync(process.execPath, ["--check", "--input-type=module"], { input: text, encoding: "utf8" });
  if (checked.status !== 0) throw new Error(`${entry} bundles to invalid JavaScript\n${checked.stderr}`);
  return text;
}

/** The bundle of one UI plugin, built in memory. Input: the folder name. Output: the text. */
export function pluginBundle(name) {
  return bundle(join(PLUGINS_DIR, name, "src/plugin.ts"));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const wanted = process.argv.slice(2);
  for (const name of wanted.length > 0 ? wanted : pluginNames()) {
    const out = join(PLUGINS_DIR, name, "dist");
    mkdirSync(out, { recursive: true });
    writeFileSync(join(out, "plugin.js"), pluginBundle(name));
  }
}
