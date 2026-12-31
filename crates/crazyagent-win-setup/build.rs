use std::path::PathBuf;
use std::{env, fs};

const CARRIED: &str = "CRAZYAGENT_AGENT_ACCESS";

/// Puts the lasting program named by `CRAZYAGENT_AGENT_ACCESS` inside the installer's program,
/// or nothing when a build names none, and makes both load Windows' own libraries only and
/// carry their manifest inside.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed={CARRIED}");
    let carried = match env::var_os(CARRIED).filter(|path| !path.is_empty()) {
        Some(path) => {
            let path = PathBuf::from(path);
            println!("cargo:rerun-if-changed={}", path.display());
            fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        }
        None => Vec::new(),
    };
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    fs::write(out.join("agent-access.exe"), carried).expect("write the carried program");
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    }
}
