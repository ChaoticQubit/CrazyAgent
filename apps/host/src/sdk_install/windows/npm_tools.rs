use std::ffi::OsString;
use std::path::{Path, PathBuf};

use kernel_processes::install::{self as kernel_install, Step, Verb, system_env};
use kernel_storage::folder::Below;

use super::{VERSION_FILE, filled, standing};
use crate::layout::{NODE_FOLDER, SetupFolders};
use crate::sdk_install::archive::{STORE, contained};
use crate::sdk_install::manifests::{
    self, KIND, MISMATCH, MISSING, NATIVE_BYTES_MAX, PLACE, PLACEHOLDER_BYTES_MAX, PLATFORM,
    Package, SIZE, WRAPPER_BIN, WRAPPER_NAME, Wrapper,
};
use crate::sdk_install::pinned::{
    CLAUDE_PACKAGE, CODEX_PACKAGE, NODE_MISSING, NOT_INSTALLED_HERE, NPM_LIMIT, npm_config,
    npm_step, said,
};
use crate::sdk_install::{Ran, Recipe, UNPINNED};

const NODE: &str = "node.exe";

/// npm's own script in the folder of the pinned Node.
const SCRIPT: &str = "node_modules/npm/bin/npm-cli.js";

/// The leaf of npm's cache in the install home.
const CACHE: &str = "npm-cache";

const MODULES: &str = "node_modules";

/// The leaves in the setup folder of the two command line tools.
pub(super) const CLAUDE_FOLDER: &str = "claude-code";
pub(super) const CODEX_FOLDER: &str = "codex";

/// Each target with what the npm packages of its native programs call it.
const KEYS: [(&str, &str); 2] = [
    ("x86_64-pc-windows-msvc", "win32-x64"),
    ("aarch64-pc-windows-msvc", "win32-arm64"),
];

fn key_of(target: &str) -> Result<&'static str, &'static str> {
    KEYS.iter()
        .find(|(triple, _)| *triple == target)
        .map(|(_, key)| *key)
        .ok_or(PLATFORM)
}

/// The path of a checked program in the folder npm filled, and its release.
type Checked = (String, String);

/// How the npm of the pinned Node is started, before npm's own words: `node.exe` on npm's
/// script, so that nothing goes through a command interpreter. Input: the setup folder. Output:
/// the step, or `install_node_missing` unless both are plain files in the app's own Node with no
/// link on the way.
pub(in crate::sdk_install) fn npm(setup: &Path) -> Result<Step, &'static str> {
    let node = standing(setup, NODE_FOLDER);
    let leaf = node.file_name().and_then(|leaf| leaf.to_str());
    let leaf = leaf.ok_or(NODE_MISSING)?;
    let held = Below::open(setup).map_err(|_| NODE_MISSING)?;
    for name in [NODE, SCRIPT] {
        match held.file(format!("{leaf}/{name}").as_bytes()) {
            Ok(Some(_)) => {}
            _ => return Err(NODE_MISSING),
        }
    }
    Ok(Step {
        program: node.join(NODE),
        args: vec![node.join(SCRIPT).into_os_string()],
        env: Vec::new(),
    })
}

/// The whole environment of an npm run: the system's folders, the install home in the place of
/// every folder of the owner, a cache in it, and [`npm_config`]. No command files are made for
/// what is installed. Input: the setup folders. Output: the pairs.
pub(in crate::sdk_install) fn npm_env(setup: &SetupFolders) -> Vec<(&'static str, OsString)> {
    let home = setup.home.as_os_str();
    let mut env = system_env();
    env.extend(
        ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"].map(|name| (name, home.into())),
    );
    env.extend(npm_config(setup));
    env.push(("npm_config_cache", setup.home.join(CACHE).into()));
    env.push(("npm_config_bin_links", "false".into()));
    env
}

/// Installs or updates Claude Code or Codex in a folder of its own, checked before it takes the
/// place of the one before. The caller holds the setup lock. Inputs: the prepared setup folders,
/// how npm is started, the target triple and the recipe. Output: what ran, a failed npm run
/// with what it said included, which leaves the old tool.
///
/// # Errors
///
/// `installer_not_installed_here` for an update of what is not installed, as [`filled`], the
/// run's own code, or an `install_native_*` code for a package that fails a check.
pub(in crate::sdk_install) fn install_cli(
    setup: &SetupFolders,
    npm: &Step,
    target: &str,
    recipe: &Recipe,
) -> Result<Ran, &'static str> {
    let Recipe::NpmGlobal { package, verb, .. } = recipe else {
        return Err(UNPINNED);
    };
    type Check = fn(&Path, &str) -> Result<Checked, &'static str>;
    let (folder, check): (_, Check) = match package.as_str() {
        CLAUDE_PACKAGE => (CLAUDE_FOLDER, place_claude),
        CODEX_PACKAGE => (CODEX_FOLDER, check_codex),
        _ => return Err(UNPINNED),
    };
    key_of(target)?;
    let installed = standing(&setup.setup, folder).join(MODULES).join(package);
    if *verb == Verb::Update && !installed.is_dir() {
        return Err(NOT_INSTALLED_HERE);
    }
    let env = npm_env(setup);
    let hidden = env.iter().map(|(_, value)| value.clone()).collect();
    filled(&setup.setup, folder, hidden, |out| {
        let step = npm_step(recipe, npm, out)?;
        let failed = said(kernel_install::run(&step, &env, &setup.home, NPM_LIMIT)?);
        if failed.is_none() {
            contained(out)?;
            let (program, version) = check(out, target)?;
            std::fs::write(out.join(program).with_file_name(VERSION_FILE), version)
                .map_err(|_| STORE)?;
        }
        Ok(failed)
    })
}

/// The folders the two command line tools' own programs are in. Inputs: the setup folder and the
/// target triple. Output: them, whether or not the tools are installed.
pub(in crate::sdk_install) fn cli_folders(setup: &Path, target: &str) -> Vec<PathBuf> {
    let claude = format!("{MODULES}/{CLAUDE_PACKAGE}/{WRAPPER_BIN}");
    let codex = key_of(target).ok().map(|key| codex_program(target, key));
    [(CLAUDE_FOLDER, Some(claude)), (CODEX_FOLDER, codex)]
        .into_iter()
        .filter_map(|(folder, program)| {
            let program = standing(setup, folder).join(program?);
            Some(program.parent()?.components().collect())
        })
        .collect()
}

fn codex_package(key: &str) -> String {
    format!("{MODULES}/{CODEX_PACKAGE}/{MODULES}/{CODEX_PACKAGE}-{key}")
}

fn codex_program(target: &str, key: &str) -> String {
    format!("{}/vendor/{target}/bin/codex.exe", codex_package(key))
}

/// Puts Claude Code's native program over its wrapper's placeholder, the one job of the
/// wrapper's install script, which never runs. Inputs: the folder npm filled and the target.
/// Output: the placed program, or an `install_native_*` code.
fn place_claude(out: &Path, target: &str) -> Result<Checked, &'static str> {
    let key = key_of(target)?;
    let held = Below::open(out).map_err(|_| KIND)?;
    let wrapper = format!("{MODULES}/{CLAUDE_PACKAGE}");
    let platform = format!("{wrapper}/{MODULES}/{WRAPPER_NAME}-{key}");
    let told: Wrapper = manifest(&held, &wrapper)?;
    manifests::check(&told, &manifest(&held, &platform)?, key)?;
    let native = format!("{platform}/claude.exe");
    check_native(&held, &native)?;
    let program = format!("{wrapper}/{WRAPPER_BIN}");
    held.replace(native.as_bytes(), program.as_bytes())
        .map_err(|_| PLACE)?;
    Ok((program, told.version))
}

/// Checks that Codex came with the native program of the target and of its own release, which
/// stays where its package has it, beside the files it needs. Inputs and output: as
/// [`place_claude`].
fn check_codex(out: &Path, target: &str) -> Result<Checked, &'static str> {
    let key = key_of(target)?;
    let held = Below::open(out).map_err(|_| KIND)?;
    let wrapper: Package = manifest(&held, &format!("{MODULES}/{CODEX_PACKAGE}"))?;
    let platform: Package = manifest(&held, &codex_package(key))?;
    let same = wrapper.name == CODEX_PACKAGE
        && platform.name == CODEX_PACKAGE
        && platform.version == format!("{}-{key}", wrapper.version);
    if !same {
        return Err(MISMATCH);
    }
    let program = codex_program(target, key);
    check_native(&held, &program)?;
    Ok((program, wrapper.version))
}

/// Reads the manifest of a package. Inputs: the folder npm filled and the package's path in it.
fn manifest<T: for<'de> serde::Deserialize<'de>>(
    held: &Below,
    package: &str,
) -> Result<T, &'static str> {
    let (file, length) = plain(held, &format!("{package}/package.json"))?;
    manifests::read(file, length)
}

/// Whether a native program is a plain file of a size one can have.
fn check_native(held: &Below, path: &str) -> Result<(), &'static str> {
    let (_, length) = plain(held, path)?;
    if (PLACEHOLDER_BYTES_MAX + 1..=NATIVE_BYTES_MAX).contains(&length) {
        Ok(())
    } else {
        Err(SIZE)
    }
}

/// A plain file and its length, `install_native_missing` or `install_native_kind`.
fn plain(held: &Below, path: &str) -> Result<(std::fs::File, u64), &'static str> {
    let file = held.file(path.as_bytes()).map_err(|_| KIND)?;
    let file = file.ok_or(MISSING)?;
    let length = file.metadata().map_err(|_| KIND)?.len();
    Ok((file, length))
}

#[cfg(test)]
mod tests;
