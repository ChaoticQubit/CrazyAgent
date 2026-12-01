import assert from "node:assert/strict";
import { rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { test } from "node:test";

import { run } from "./engine-guard.mjs";
import { ADVICE, builder, repository } from "./engine-guard-fixtures.mjs";

test("a module declared only for tests is test code with its folder", () => {
  const files = {
    "crates/a/src/lib.rs": '#[cfg(all(test, windows))]\nmod engine_rows;\n',
    "crates/a/src/engine_rows.rs": builder("planted", false),
  };
  const root = repository(files, {});
  try {
    assert.deepEqual(run(root), []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a module a production mod declares stays read when a test-only #[path] names it too", () => {
  const files = {
    "crates/a/src/lib.rs": 'mod launch;\n#[cfg(test)]\n#[path = "launch.rs"]\nmod twin;\n',
    "crates/a/src/launch.rs": builder("planted", false),
  };
  const root = repository(files, {});
  try {
    assert.deepEqual(run(root), [
      `crates/a/src/launch.rs:4: fn planted installs a sandbox with no guard_engine; ${ADVICE}`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("a module a test-only module declares stays test code; one production reaches is read", () => {
  const nested = "crates/a/src/fixtures/nested.rs";
  const files = {
    "crates/a/src/lib.rs": "#[cfg(test)]\nmod fixtures;\n",
    "crates/a/src/fixtures.rs": "mod nested;\n",
    [nested]: builder("planted", false),
  };
  const root = repository(files, {});
  try {
    assert.deepEqual(run(root), []);
    const reached = '#[cfg(test)]\nmod fixtures;\n#[path = "fixtures/nested.rs"]\nmod nested;\n';
    writeFileSync(path.join(root, "crates/a/src/lib.rs"), reached);
    assert.deepEqual(run(root), [
      `${nested}:4: fn planted installs a sandbox with no guard_engine; ${ADVICE}`,
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
