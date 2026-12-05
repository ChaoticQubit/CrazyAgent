use crate::code_gate::{self, CodeSource};
use crate::manifest;
use crate::problem::Problem;

/// A wasm manifest that reads. Output: the manifest.
fn wasm_manifest() -> manifest::Manifest {
    manifest::parse(
        "plugin = \"counter\"\ntier = \"t3\"\nkind = \"wasm\"\nversion = 1\npermissions = [\"projects.read\"]\nmodule = \"m.wasm\"\nfiles = [\"m.wasm\"]\n",
    )
    .expect("the wasm manifest reads")
}

#[test]
fn advanced_is_off() {
    assert!(!code_gate::advanced_enabled());
}

#[test]
fn load_code_refuses_every_source_while_off() {
    let manifest = wasm_manifest();
    for source in [
        CodeSource::Bundled,
        CodeSource::Folder,
        CodeSource::Git,
        CodeSource::Project,
    ] {
        let refused = code_gate::load_code(&manifest, source).expect_err("code stays off");
        assert_eq!(
            refused,
            Problem::new("plugin_code_off", None, None),
            "{source:?}"
        );
        assert_eq!(
            refused.message,
            "Code plugins are off. Turn on Advanced in Settings to run them."
        );
    }
}

#[test]
fn load_code_refuses_a_manifest_with_no_code() {
    let setting = manifest::parse(
        "plugin = \"agent-quit\"\ntier = \"t2\"\nkind = \"setting\"\nversion = 1\npermissions = []\n",
    )
    .expect("the setting reads");
    assert_eq!(
        code_gate::load_code(&setting, CodeSource::Folder).expect_err("no code to load"),
        Problem::new("plugin_manifest_invalid", None, Some("kind"))
    );
}
