//! Lists every built UI plugin bundle for the terminal client to carry.

use std::fmt::Write;
use std::path::PathBuf;

fn main() -> std::io::Result<()> {
    let manifest = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_default());
    let plugins = manifest.join("../../plugins/t3").canonicalize()?;
    println!("cargo:rerun-if-changed={}", plugins.display());
    let mut found = Vec::new();
    for entry in std::fs::read_dir(&plugins)? {
        let folder = entry?.path();
        let bundle = folder.join("dist/plugin.js");
        if let (true, Some(name)) = (
            bundle.is_file(),
            folder.file_name().and_then(|n| n.to_str()),
        ) {
            println!("cargo:rerun-if-changed={}", bundle.display());
            found.push((name.to_owned(), bundle.display().to_string()));
        }
    }
    found.sort();
    let mut table = String::from("&[\n");
    for (name, path) in found {
        let _ = writeln!(table, "    ({name:?}, include_str!({path:?})),");
    }
    table.push_str("]\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap_or_default());
    std::fs::write(out.join("bundles.rs"), table)
}
