/// The common controls a program names in its manifest to be given version 6 of them.
const COMMON_CONTROLS: &str = "type='win32' name='Microsoft.Windows.Common-Controls' \
    version='6.0.0.0' processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'";

/// Gives this crate's test programs a manifest on Windows. tauri imports `TaskDialogIndirect`,
/// which only version 6 of the common controls has, and Windows does not start a program that
/// has no manifest for it. The app has its own; these arguments never reach a crate that uses
/// this one.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let is = |name: &str, value: &str| std::env::var(name).is_ok_and(|found| found == value);
    if is("CARGO_CFG_TARGET_OS", "windows") && is("CARGO_CFG_TARGET_ENV", "msvc") {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg=/MANIFESTDEPENDENCY:{COMMON_CONTROLS}");
    }
}
