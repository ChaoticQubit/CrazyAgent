import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { extname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { TextDecoder } from "node:util";

const sourceExtensions = new Set([
  ".rs", ".sql", ".js", ".jsx", ".ts", ".tsx", ".mjs", ".cjs", ".py", ".sh",
]);
const excludedParts = new Set([
  "test", "tests", "__tests__", "testdata", "fixtures", "snapshots",
]);
const decoder = new TextDecoder("utf-8", { fatal: true });
const sqlIdentifier = String.raw`(?:(?:\\?["'` + "`" + String.raw`])?[a-z_][\w$]*(?:\\?["'` + "`" + String.raw`])?|\[[^\]\r\n]+\])`;
const sqlTrivia = String.raw`(?:\s|/\*[\s\S]*?\*/|--[^\r\n]*(?:\r?\n|$))`;
const gap = `${sqlTrivia}+`;
const space = `${sqlTrivia}*`;
const qualifier = String.raw`(?:${sqlIdentifier}${space}\.${space})?`;
const quoted = (word) =>
  String.raw`(?:\\?["'` + "`" + String.raw`])?${word}(?:\\?["'` + "`" + String.raw`])?|\[${word}\]`;
const legacyTables = new Set(["projects_home", "projects_home_move"]);
const legacyIdentifier = `(${quoted("projects_home(?:_move)?")})(?![\\w$])`;
const sqliteCatalog = `(?:${quoted("sqlite_(?:schema|master|temp_schema|temp_master)")})(?![\\w$])`;
const tablePositions = [
  String.raw`\b(?:from|join|into|references|update(?:${gap}or${gap}\w+)?)${gap}${qualifier}${legacyIdentifier}`,
  String.raw`\b(?:create${gap}(?:temp(?:orary)?${gap})?|alter${gap}|drop${gap})table${gap}(?:if${gap}(?:not${gap})?exists${gap})?${qualifier}${legacyIdentifier}`,
  String.raw`\b(?:create${gap}(?:unique${gap})?index|create${gap}trigger)\b[^;]{0,512}?\bon${gap}${qualifier}${legacyIdentifier}`,
  String.raw`\bpragma${gap}${qualifier}table_(?:x?info|list)${space}\(${space}${legacyIdentifier}`,
  String.raw`\balter${gap}table${gap}${qualifier}${sqlIdentifier}${gap}rename${gap}to${gap}${legacyIdentifier}`,
  String.raw`\bfrom${gap}${qualifier}${sqliteCatalog}[^;]{0,512}?\b(?:where|and|or)${gap}${qualifier}(?:${quoted("(?:name|tbl_name)")})${space}(?:==?|is${gap})${space}${legacyIdentifier}`,
].map((pattern) => new RegExp(pattern, "gi"));

function legacyTableUses(source) {
  return tablePositions
    .flatMap((pattern) => Array.from(source.matchAll(pattern), ([, identifier]) =>
      identifier.replace(/[\\'"\[\]`]/g, "").toLowerCase(),
    ))
    .filter((identifier) => legacyTables.has(identifier));
}

function isProductionSource(path) {
  const parts = path.split("/");
  return (
    sourceExtensions.has(extname(path)) &&
    !(parts[0] === "crates" && parts[1] === "crazyagent") &&
    !parts.some((part) => excludedParts.has(part)) &&
    !/(?:[_.](?:spec|test|tests)|\/tests)\.[^.]+$/.test(path)
  );
}

function assertNoLegacyTables(root) {
  for (const scope of ["apps", "crates", "plugins"]) {
    const paths = decoder
      .decode(execFileSync("git", [
        "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--", scope,
      ], { cwd: root }))
      .split("\0")
      .filter(isProductionSource);
    assert.ok(paths.length > 0, `no production source scanned in ${scope}`);
    for (const path of paths) {
      const source = decoder.decode(readFileSync(join(root, path)));
      assert.deepEqual(legacyTableUses(source), [], `${path} names a legacy SQL table`);
    }
  }
}

test("non-engine production source names no legacy home SQL tables", () => {
  assertNoLegacyTables(fileURLToPath(new URL("../../../../", import.meta.url)));
});

test("legacy SQL guard rejects quoted and unquoted SQL and allows protocol names", () => {
  const root = mkdtempSync(join(tmpdir(), "ph-hsm-guard-"));
  try {
    execFileSync("git", ["init", "--quiet"], { cwd: root });
    assert.throws(() => assertNoLegacyTables(root), /no production source scanned in apps/);
    for (const scope of ["apps", "crates", "plugins"]) {
      mkdirSync(join(root, scope));
      writeFileSync(join(root, scope, "source.rs"), 'let operation = "projects_home";');
    }
    writeFileSync(join(root, "crates", "source.rs"), [
      'let operation = "projects_home";',
      "SELECT path FROM projects_home_archive",
      "ALTER TABLE current_home RENAME COLUMN path TO projects_home",
      "SELECT name FROM sqlite_schema WHERE name = 'projects_home_archive'",
    ].join("\n"));
    assertNoLegacyTables(root);
    for (const sql of [
      "select path from projects_home",
      'delete from main."projects_home_move"',
      "CREATE TABLE IF NOT EXISTS [Projects_Home] (path TEXT)",
      "select path from `projects_home`",
      String.raw`UPDATE \"projects_home_move\" SET exchange = 1`,
      "SELECT 1 FROM sqlite_master WHERE type='table' AND name='projects_home_move'",
      'SELECT 1 FROM main."sqlite_schema" WHERE "tbl_name" = \'projects_home\'',
      "SELECT path FROM /* home lookup */ projects_home",
      "SELECT path FROM -- home lookup\n projects_home",
      "ALTER /* keep old name out */ TABLE current_home RENAME /* table */ TO [projects_home]",
    ]) {
      writeFileSync(join(root, "crates", "source.rs"), sql);
      assert.throws(() => assertNoLegacyTables(root), /crates\/source\.rs names a legacy SQL table/);
    }
    writeFileSync(join(root, "crates", "source.rs"), Buffer.from([0xff]));
    assert.throws(() => assertNoLegacyTables(root), { code: "ERR_ENCODING_INVALID_ENCODED_DATA" });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
