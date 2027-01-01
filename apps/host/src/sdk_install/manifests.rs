use std::collections::HashMap;
use std::fs::File;
use std::io::Read;

use serde::Deserialize;

pub(crate) const MANIFEST_BYTES_MAX: u64 = 64 * 1024;
pub(crate) const NATIVE_BYTES_MAX: u64 = 1 << 30;
pub(crate) const PLACEHOLDER_BYTES_MAX: u64 = 4096;

const _: () = assert!(PLACEHOLDER_BYTES_MAX < NATIVE_BYTES_MAX);

pub(crate) const PLATFORM: &str = "install_native_platform";
pub(crate) const MISSING: &str = "install_native_missing";
pub(crate) const KIND: &str = "install_native_kind";
pub(crate) const SIZE: &str = "install_native_size";
pub(crate) const MANIFEST: &str = "install_native_manifest";
pub(crate) const MISMATCH: &str = "install_native_mismatch";
pub(crate) const PLACE: &str = "install_native_place";

pub(super) const WRAPPER_NAME: &str = "@anthropic-ai/claude-code";
pub(super) const WRAPPER_BIN: &str = "bin/claude.exe";

#[derive(Deserialize)]
struct Bin {
    claude: String,
}

/// What Claude Code's wrapper package says of itself.
#[derive(Deserialize)]
pub(super) struct Wrapper {
    name: String,
    pub(super) version: String,
    bin: Bin,
    #[serde(rename = "optionalDependencies")]
    optional: HashMap<String, String>,
}

/// The name and version any package says it has.
#[derive(Deserialize)]
pub(super) struct Package {
    pub(super) name: String,
    pub(super) version: String,
}

/// Reads a package's manifest. Inputs: the open file and its length. Output: it, or
/// `install_native_size` for one over [`MANIFEST_BYTES_MAX`] or `install_native_manifest` for
/// one that cannot be read as such.
pub(super) fn read<T: for<'de> Deserialize<'de>>(
    manifest: File,
    listed: u64,
) -> Result<T, &'static str> {
    let fits = |length: u64| {
        if length <= MANIFEST_BYTES_MAX {
            Ok(())
        } else {
            Err(SIZE)
        }
    };
    fits(listed)?;
    let mut body = Vec::new();
    let read = manifest
        .take(MANIFEST_BYTES_MAX + 1)
        .read_to_end(&mut body)
        .map_err(|_| MANIFEST)?;
    fits(read as u64)?;
    serde_json::from_slice(&body).map_err(|_| MANIFEST)
}

/// Whether Claude Code's wrapper and its package for one platform are of one release. Inputs: the
/// two manifests and the platform's key. Output: nothing, `install_native_manifest` for a wrapper
/// that does not name the platform or an empty version, or `install_native_mismatch`.
pub(super) fn check(wrapper: &Wrapper, platform: &Package, key: &str) -> Result<(), &'static str> {
    let platform_name = format!("{WRAPPER_NAME}-{key}");
    let Some(optional) = wrapper.optional.get(&platform_name) else {
        return Err(MANIFEST);
    };
    if wrapper.version.is_empty() || platform.version.is_empty() || optional.is_empty() {
        return Err(MANIFEST);
    }
    if wrapper.name != WRAPPER_NAME
        || wrapper.bin.claude != WRAPPER_BIN
        || platform.name != platform_name
    {
        return Err(MISMATCH);
    }
    if wrapper.version != *optional || wrapper.version != platform.version {
        return Err(MISMATCH);
    }
    Ok(())
}
