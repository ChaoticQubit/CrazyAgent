use std::path::PathBuf;

use crazyagent_cap::Access;

use super::*;

/// Names a folder of the sdk tree. Input: its path below `crates/sdk`. Output: the folder.
fn sdk(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(path)
}

/// Parses `.cap` sources named by their stems. Input: stems with sources.
/// Output: the stems with their parsed files; panics on a grammar refusal.
fn parsed<'s>(sources: &[(&'s str, &str)]) -> Vec<(&'s str, File)> {
    sources
        .iter()
        .map(|(stem, source)| {
            (
                *stem,
                crazyagent_cap::parse_as(stem, source).expect("parses"),
            )
        })
        .collect()
}

/// Generates the SDK from the checked-in `.cap` files. Output: the generated files.
fn generated_from_caps() -> Vec<(String, String)> {
    let loaded = load(&sdk("caps")).expect("the caps load");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    rust(&borrowed).expect("the caps generate")
}

/// Lists the stems of the checked-in `.cap` files. Output: the stems, sorted.
fn cap_stems() -> Vec<String> {
    let mut stems: Vec<String> = fs::read_dir(sdk("caps"))
        .expect("the caps folder reads")
        .map(|entry| entry.expect("a caps entry reads").path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("cap"))
        .map(|path| {
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .expect("a cap stem is text")
                .to_owned()
        })
        .collect();
    stems.sort();
    stems
}

/// Runs capgen over sources that must be refused. Input: stems with sources.
/// Output: the refusal code; panics when capgen accepts them.
fn refused(sources: &[(&str, &str)]) -> &'static str {
    match rust(&parsed(sources)) {
        Ok(files) => panic!("generated, expected a refusal: {files:?}"),
        Err(error) => error.code,
    }
}

#[test]
fn settings_cap_generates_the_checked_in_files() {
    let files = generated_from_caps();
    let mut expected = vec![
        "envelope/mod.rs".to_owned(),
        "host.rs".to_owned(),
        "mod.rs".to_owned(),
    ];
    for stem in cap_stems() {
        expected.push(format!("{stem}.rs"));
        expected.push(format!("envelope/{stem}.rs"));
    }
    expected.sort();
    assert!(expected.len() > 3, "the caps folder holds no cap");
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        drift(&sdk("rust/src/generated"), &files),
        Vec::<String>::new()
    );
}

#[test]
fn generation_is_deterministic() {
    assert_eq!(generated_from_caps(), generated_from_caps());
}

#[test]
fn a_renamed_field_changes_the_output() {
    let source = fs::read_to_string(sdk("caps/settings.cap")).expect("settings.cap reads");
    let renamed = source.replace("hours: u16", "hour_count: u16");
    assert_ne!(renamed, source);
    let loaded = load(&sdk("caps")).expect("the caps load");
    let fed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| match stem.as_str() {
            "settings" => (
                "settings",
                crazyagent_cap::parse_as("settings", &renamed).expect("parses"),
            ),
            other => (other, file.clone()),
        })
        .collect();
    assert_eq!(
        fed.iter()
            .map(|(stem, _)| stem.to_string())
            .collect::<Vec<_>>(),
        cap_stems()
    );
    let files = rust(&fed).expect("generates");
    assert_eq!(
        drift(&sdk("rust/src/generated"), &files),
        vec!["settings.rs".to_owned()]
    );
}

#[test]
fn a_rust_reserved_name_is_refused() {
    for source in [
        "type A { type: u16 }",
        "type Self { a: u16 }",
        "type Option { a: u16 }",
        "type Host { a: u16 }",
        "type Access { a: u16 }",
        "enum Mode { gen }",
        "enum Result { a }",
        "type Serialize { a: u16 }",
        "capability s.match() -> unit tier: t1 needs: s.w access: read words: \"w\"",
        "capability s.a(async: u16) -> unit tier: t1 needs: s.w access: read words: \"w\"",
    ] {
        assert_eq!(
            refused(&[("s", source)]),
            "capgen_reserved_name",
            "{source}"
        );
    }
    assert_eq!(
        refused(&[("crate", "type A { a: u16 }")]),
        "capgen_reserved_name"
    );
    assert_eq!(
        refused(&[("host", "type A { a: u16 }")]),
        "capgen_reserved_name"
    );
}

#[test]
fn two_capabilities_mapping_to_one_method_are_refused() {
    assert_eq!(
        refused(&[
            (
                "a",
                "capability a.b_c() -> unit tier: t1 needs: a.w access: read words: \"w\""
            ),
            (
                "a_b",
                "capability a_b.c() -> unit tier: t1 needs: a.w access: read words: \"w\""
            ),
        ]),
        "capgen_name_collision"
    );
}

#[test]
fn a_capability_outside_its_file_is_refused() {
    assert_eq!(
        refused(&[(
            "settings",
            "capability other.save() -> unit tier: t1 needs: a.w access: read words: \"w\""
        )]),
        "capgen_name_outside_file"
    );
}

#[test]
fn mod_rs_lists_every_capability_once_in_file_order() {
    let files = rust(&parsed(&[
        (
            "beta",
            "capability beta.two() -> unit tier: t2 needs: beta.w access: read words: \"w\"\ncapability beta.three() -> unit tier: t1 needs: beta.w access: read words: \"w\"",
        ),
        ("alpha", "capability alpha.one() -> unit tier: t1 needs: alpha.r access: read words: \"w\""),
    ]))
    .expect("generates");
    let module = &files
        .iter()
        .find(|(path, _)| path == "mod.rs")
        .expect("mod.rs")
        .1;
    assert!(
        module.contains(
            "pub const CAPABILITIES: [crate::Capability; 3] = [alpha::ONE, beta::TWO, beta::THREE];\n"
        ),
        "{module}"
    );
}

/// Generates `mod.rs` from one `.cap` file and returns its `CAPABILITIES` item, from the
/// const line to the end. Inputs: the stem and the source. Output: the item text.
fn capabilities_item(stem: &str, source: &str) -> String {
    let files = rust(&parsed(&[(stem, source)])).expect("generates");
    let module = &files
        .iter()
        .find(|(path, _)| path == "mod.rs")
        .expect("mod.rs")
        .1;
    let start = module.find("pub const CAPABILITIES").expect("the list");
    assert!(!module.contains("rustfmt::skip"), "{module}");
    module[start..].to_owned()
}

#[test]
fn the_capability_list_takes_the_layout_rustfmt_gives_it() {
    assert_eq!(
        capabilities_item(
            "settings",
            "capability settings.save_quit() -> unit tier: t1 needs: settings.write access: read words: \"w\"\n\
             capability settings.save_tabs() -> unit tier: t1 needs: settings.write access: read words: \"w\"\n\
             capability settings.save_home() -> unit tier: t1 needs: settings.write access: read words: \"w\"",
        ),
        "pub const CAPABILITIES: [crate::Capability; 3] = [\n    settings::SAVE_QUIT,\n    settings::SAVE_TABS,\n    settings::SAVE_HOME,\n];\n"
    );
    assert_eq!(
        capabilities_item(
            "processes",
            "capability processes.spawn_and_wait_for() -> unit tier: t1 needs: processes.run access: read words: \"w\"\n\
             capability processes.output_of_command() -> unit tier: t1 needs: processes.run access: read words: \"w\"",
        ),
        "pub const CAPABILITIES: [crate::Capability; 2] =\n    [processes::SPAWN_AND_WAIT_FOR, processes::OUTPUT_OF_COMMAND];\n"
    );
}

#[test]
fn generation_fails_closed_without_rustfmt() {
    let missing = std::ffi::OsStr::new("/nonexistent/capgen-test/rustfmt");
    let refused = crate::rustfmt_with(
        missing,
        &crate::rustfmt_config(),
        "mod.rs",
        "pub mod host;\n",
        crate::RUSTFMT_DEADLINE,
    )
    .unwrap_err();
    assert_eq!(refused.code, "capgen_rustfmt_missing");
    assert_eq!(refused.file, "mod.rs");
    assert!(
        refused.detail.contains("rustup component add rustfmt"),
        "{}",
        refused.detail
    );
}

/// What a row that reads files gives back: nothing, or the first error with its path.
type Checked = Result<(), Box<dyn std::error::Error>>;

/// Reads one file for a row. Input: the path. Output: the text, or an error naming the path.
fn read(path: &Path) -> Result<String, Box<dyn std::error::Error>> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()).into())
}

/// Generates the test module from the fixture `.cap`. Output: its text, or the read, parse
/// or generation error.
fn fixture_module() -> Result<String, Box<dyn std::error::Error>> {
    let source = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("fixture/fixture.cap"))?;
    let file = crazyagent_cap::parse_as("fixture", &source)
        .map_err(|error| format!("fixture.cap: {error:?}"))?;
    rust_test_module("fixture", &file).map_err(|error| format!("fixture.cap: {error:?}").into())
}

/// Returns the derive line written above one generated item. Inputs: the module text and
/// the item's head, such as `pub struct Pair`. Output: the derive line.
fn derive_of<'t>(module: &'t str, head: &str) -> &'t str {
    let at = module
        .find(&format!("{head} {{"))
        .expect("the item is generated");
    module[..at]
        .lines()
        .rev()
        .find(|line| line.starts_with("#[derive("))
        .expect("the item has a derive line")
}

#[test]
fn the_fixture_generates_the_checked_in_test_module() -> Checked {
    let checked_in = read(&sdk("rust/src/fixture_generated.rs"))?;
    assert_eq!(fixture_module()?, checked_in);
    Ok(())
}

#[test]
fn derives_follow_the_fields() -> Checked {
    let module = fixture_module()?;
    assert_eq!(
        derive_of(&module, "pub struct Header"),
        "#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]"
    );
    assert_eq!(
        derive_of(&module, "pub struct Pair"),
        "#[derive(Clone, Copy, PartialEq, Eq)]"
    );
    assert_eq!(
        derive_of(&module, "pub struct Keyed"),
        "#[derive(Clone, PartialEq, Eq)]"
    );
    assert_eq!(
        derive_of(&module, "pub struct Secret"),
        "#[derive(Clone, Copy, PartialEq, Eq, Hash)]"
    );
    assert_eq!(
        derive_of(&module, "pub enum Method"),
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]"
    );
    for (head, denies) in [
        ("pub struct Header", true),
        ("pub struct Pair", false),
        ("pub struct Keyed", false),
    ] {
        let at = module
            .find(&format!("{head} {{"))
            .expect("the item is generated");
        let block = module[..at]
            .rsplit("\n\n")
            .next()
            .expect("the item's block");
        assert_eq!(block.contains("deny_unknown_fields"), denies, "{head}");
    }
    Ok(())
}

#[test]
fn wrapped_types_use_alloc_and_core_paths() -> Checked {
    let module = fixture_module()?;
    for line in [
        "    pub headers: alloc::vec::Vec<Header>,\n",
        "    pub body: core::option::Option<alloc::vec::Vec<u8>>,\n",
        "    pub timeout_ms: core::option::Option<u32>,\n",
    ] {
        assert!(module.contains(line), "{line}");
    }
    Ok(())
}

#[test]
fn bound_checks_are_written_for_every_capability_in_both_directions() -> Checked {
    let module = fixture_module()?;
    for function in ["send", "reveal", "pair", "count", "wrap", "shadow"] {
        for direction in ["input", "output"] {
            let head = format!("pub fn check_{function}_{direction}(");
            assert_eq!(module.matches(&head).count(), 1, "{head}");
        }
    }
    for unbounded in [
        "pub fn check_reveal_input(_secret: &Secret) -> Result<(), Refusal> {\n    Ok(())\n}\n",
        "pub fn check_pair_output(_output: &()) -> Result<(), Refusal> {\n    Ok(())\n}\n",
        "pub fn check_count_output(_output: &u32) -> Result<(), Refusal> {\n    Ok(())\n}\n",
    ] {
        assert!(module.contains(unbounded), "{unbounded}");
    }
    assert!(
        module.contains(
            "pub fn check_pair_input(_pair: &Pair, keyed: &Keyed) -> Result<(), Refusal> {\n"
        ),
        "{module}"
    );
    let service = generated_from_caps()
        .into_iter()
        .find(|(path, _)| path == "service.rs")
        .expect("service.rs")
        .1;
    assert_eq!(service.matches("pub fn check_").count(), 8, "{service}");
    assert!(!service.contains("alloc::"), "{service}");
    Ok(())
}

#[test]
fn settings_changes_only_by_the_caller_the_tier_and_its_checks() {
    let settings = generated_from_caps()
        .into_iter()
        .find(|(path, _)| path == "settings.rs")
        .expect("settings.rs")
        .1;
    assert!(settings.contains(
        "    fn save_quit(&self, caller: &'static str, settings: QuitSettings) -> Result<(), Refusal>;\n"
    ));
    assert!(settings.contains("    tier: Tier::Kernel,\n"));
    assert!(settings.contains(
        "pub fn save_quit(host: &dyn Host, settings: QuitSettings) -> Result<(), Refusal> {\n    host.settings_save_quit(settings)\n}\n"
    ));
    assert!(settings.contains(
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]\n#[serde(deny_unknown_fields)]\npub struct QuitSettings {"
    ));
    assert!(settings.contains(
        "pub fn check_save_quit_input(_settings: &QuitSettings) -> Result<(), Refusal> {\n    Ok(())\n}\n"
    ));
    assert!(settings.contains(
        "pub fn check_save_quit_output(_output: &()) -> Result<(), Refusal> {\n    Ok(())\n}\n"
    ));
}

#[test]
fn caller_is_a_reserved_input_name() {
    assert_eq!(
        refused(&[(
            "s",
            "capability s.a(caller: u16) -> unit tier: t1 needs: s.w access: read words: \"w\""
        )]),
        "capgen_reserved_name"
    );
}

#[test]
fn a_bounded_type_named_twice_is_written_once() {
    let source = "type Zeta { t: text }\ntype Alpha { zeta: Zeta, more: list<Zeta> }\n\
                  capability s.a(alpha: Alpha) -> Zeta tier: t1 needs: s.w access: read words: \"w\"";
    let module =
        crate::rust::test_module("s", &crazyagent_cap::parse_as("s", source).expect("parses"))
            .expect("generates");
    assert_eq!(module.matches("fn fits_zeta(").count(), 1, "{module}");
    assert_eq!(module.matches("fn fits_alpha(").count(), 1, "{module}");
}

#[test]
fn a_capability_named_like_a_generated_check_is_refused() {
    assert_eq!(
        refused(&[(
            "s",
            "type R { b: bytes }\ncapability s.fits_r() -> R tier: t1 needs: s.w access: read words: \"w\""
        )]),
        "capgen_name_collision"
    );
    assert_eq!(
        refused(&[(
            "s",
            "capability s.a(x: text) -> unit tier: t1 needs: s.w access: read words: \"w\"\ncapability s.check_a_input() -> unit tier: t1 needs: s.w access: read words: \"w\""
        )]),
        "capgen_name_collision"
    );
    assert_eq!(
        refused(&[(
            "s",
            "capability s.a(x: u16) -> unit tier: t1 needs: s.w access: read words: \"w\"\ncapability s.check_a_output() -> unit tier: t1 needs: s.w access: read words: \"w\""
        )]),
        "capgen_name_collision"
    );
}

/// Fields of the type below on each level of [`chain`] above the first, as many as one
/// record may hold, so a walk that does not share finished types visits
/// `FIELDS_PER_LEVEL^(RECORD_DEPTH_MAX - 1)` paths, 64^7 or about 4.4 * 10^12 (more than the
/// 2^40 of the chain this row once built), where shared work is one pass over 449 fields.
const FIELDS_PER_LEVEL: usize = crazyagent_cap::FIELDS_MAX;

/// A chain of record types as deep as the parser accepts: `T0` holds one `leaf` field and
/// each of the `RECORD_DEPTH_MAX - 1` levels above holds [`FIELDS_PER_LEVEL`] fields of
/// the level below, then one capability takes the top type. Input: the leaf type. Output:
/// the source and the top type's name.
fn chain(leaf: &str) -> (String, String) {
    let mut source = format!("type T0 {{ a: {leaf} }}\n");
    for level in 1..crazyagent_cap::RECORD_DEPTH_MAX {
        let below = level - 1;
        let fields: Vec<String> = (0..FIELDS_PER_LEVEL)
            .map(|at| format!("f{at}: T{below}"))
            .collect();
        source.push_str(&format!("type T{level} {{ {} }}\n", fields.join(", ")));
    }
    let top = format!("T{}", crazyagent_cap::RECORD_DEPTH_MAX - 1);
    source.push_str(&format!(
        "capability s.a(t: {top}) -> unit tier: t1 needs: s.w access: read words: \"w\""
    ));
    (source, top)
}

/// Generates the test module for a source on another thread and waits for it. Inputs: the
/// source and the time limit in seconds. Output: the module; panics when it is not done in
/// time.
fn generated_within(source: String, seconds: u64) -> String {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let file = crazyagent_cap::parse_as("s", &source).expect("parses");
        let module = crate::rust::test_module("s", &file).expect("generates");
        let _ = sender.send(module);
    });
    receiver
        .recv_timeout(std::time::Duration::from_secs(seconds))
        .expect("a chain of shared types generates in linear work, not once per path")
}

/// A chain of shared record types as deep as the bound generates within the time limit,
/// with the plain chain `Copy` and unchecked and the text chain checked once per type.
#[test]
fn a_deep_chain_of_shared_types_generates_without_blowing_up() {
    let (source, top) = chain("u16");
    let low = top.to_lowercase();
    let plain = generated_within(source, 30);
    let declared = format!("pub struct {top}");
    assert!(derive_of(&plain, &declared).contains("Copy"), "{plain}");
    assert!(derive_of(&plain, &declared).contains("Debug"), "{plain}");
    assert!(!plain.contains(&format!("fn fits_{low}(")), "{plain}");
    assert!(
        plain.contains(&format!(
            "pub fn check_a_input(_t: &{top}) -> Result<(), Refusal> {{\n    Ok(())\n}}\n"
        )),
        "{plain}"
    );
    let (source, _) = chain("text");
    let bounded = generated_within(source, 30);
    assert!(
        !derive_of(&bounded, &declared).contains("Copy"),
        "{bounded}"
    );
    assert_eq!(
        bounded.matches(&format!("fn fits_{low}(")).count(),
        1,
        "{bounded}"
    );
    assert_eq!(bounded.matches("fn fits_t0(").count(), 1, "{bounded}");
    assert!(bounded.contains("fn check_a_input("), "{bounded}");
}

/// Generates the SDK for sources that must generate. Input: stems with sources.
/// Output: the generated files; panics on a refusal.
fn generated(sources: &[(&str, &str)]) -> Vec<(String, String)> {
    rust(&parsed(sources)).expect("generates")
}

/// The text of one generated file. Inputs: the files and the path. Output: the text.
/// Text with every run of whitespace made one space, so a check reads the same before and
/// after rustfmt wraps a line. Input: the text. Output: the flattened text.
fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn file_text<'f>(files: &'f [(String, String)], path: &str) -> &'f str {
    &files
        .iter()
        .find(|(name, _)| name == path)
        .expect("the file is generated")
        .1
}

#[test]
fn an_unknown_foreign_stem_or_name_is_refused() {
    assert_eq!(
        refused(&[("net", "type A { s: vault.Secret }")]),
        "capgen_unknown_type"
    );
    assert_eq!(
        refused(&[
            ("net", "type A { s: option<secrets.Missing> }"),
            ("secrets", "handle Secret"),
        ]),
        "capgen_unknown_type"
    );
}

#[test]
fn a_foreign_ref_to_a_type_is_refused() {
    assert_eq!(
        refused(&[
            ("net", "type A { k: list<secrets.Key> }"),
            ("secrets", "type Key { id: u16 }"),
        ]),
        "capgen_foreign_not_leaf"
    );
}

#[test]
fn a_foreign_handle_in_an_event_is_refused() {
    let secrets = ("secrets", "handle Secret\nenum Mode { read, write }");
    assert_eq!(
        refused(&[
            (
                "net",
                "capability net.a() -> unit tier: t1 needs: net.w access: write words: \"w\" emits: E { s: secrets.Secret }"
            ),
            secrets,
        ]),
        "capgen_handle_in_event"
    );
    assert_eq!(
        refused(&[
            (
                "net",
                "type W { s: option<secrets.Secret> }\ncapability net.a() -> unit tier: t1 needs: net.w access: write words: \"w\" emits: E { w: list<W> }"
            ),
            secrets,
        ]),
        "capgen_handle_in_event"
    );
    generated(&[
        (
            "net",
            "capability net.a() -> unit tier: t1 needs: net.w access: write words: \"w\" emits: E { m: secrets.Mode }",
        ),
        secrets,
    ]);
}

#[test]
fn a_type_holding_a_foreign_handle_derives_no_debug_or_serde() {
    let files = generated(&[
        (
            "net",
            "type Held { s: option<secrets.Secret> }\ntype Plain { m: secrets.Mode, n: u16 }",
        ),
        ("secrets", "handle Secret\nenum Mode { read, write }"),
    ]);
    let net = file_text(&files, "net.rs");
    assert_eq!(
        derive_of(net, "pub struct Held"),
        "#[derive(Clone, Copy, PartialEq, Eq)]"
    );
    assert_eq!(
        derive_of(net, "pub struct Plain"),
        "#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]"
    );
}

#[test]
fn a_test_module_refuses_a_foreign_ref() {
    let file = crazyagent_cap::parse_as("net", "type A { s: secrets.Secret }").expect("parses");
    assert_eq!(
        rust_test_module("net", &file).unwrap_err().code,
        "capgen_unknown_type"
    );
}

#[test]
fn a_two_file_fixture_shares_one_handle_type() {
    let loaded = load(&sdk("capgen/fixture_two")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let files = rust(&borrowed).expect("the fixture generates");
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        vec!["host.rs", "mod.rs", "net.rs", "secrets.rs"]
    );
    assert_eq!(
        drift(&sdk("rust/src/fixture_two"), &files),
        Vec::<String>::new()
    );
    let net = file_text(&files, "net.rs");
    assert!(
        net.contains("pub bearer: core::option::Option<super::secrets::Secret>,"),
        "{net}"
    );
    assert!(
        net.contains("pub keys: alloc::vec::Vec<super::secrets::Secret>,"),
        "{net}"
    );
    assert!(!net.contains("pub struct Secret"), "{net}");
    let host = generated(&[
        (
            "net",
            "capability net.send(s: secrets.Secret) -> option<secrets.Secret> tier: t1 needs: net.send access: read words: \"w\"",
        ),
        ("secrets", "handle Secret"),
    ]);
    let host = file_text(&host, "host.rs");
    assert!(host.contains("s: super::secrets::Secret"), "{host}");
    assert!(
        host.contains("Result<core::option::Option<super::secrets::Secret>, Refusal>;"),
        "{host}"
    );
}

#[test]
fn a_self_qualified_ref_parsed_without_its_stem_is_refused() {
    let file = crazyagent_cap::parse("handle S\ntype A { s: net.S }").expect("parses");
    assert_eq!(
        rust(&[("net", file)]).unwrap_err().code,
        "cap_self_qualified"
    );
}

#[test]
fn a_call_taking_a_foreign_handle_writes_its_checks_and_traits() {
    let files = generated(&[
        (
            "net",
            "type Ring { keys: list<secrets.Secret> }\ncapability net.send(keys: list<secrets.Secret>, ring: Ring, s: secrets.Secret) -> unit tier: t1 needs: net.send access: read words: \"w\"",
        ),
        ("secrets", "handle Secret"),
    ]);
    let net = file_text(&files, "net.rs");
    let flat_net = flat(net);
    assert!(
        flat_net.contains(&flat("keys: &[super::secrets::Secret], ring: &Ring")),
        "{net}"
    );
    assert!(
        flat_net.contains(&flat(
            "keys.len() <= crate::LIST_ITEMS_MAX && self::fits_ring(ring)"
        )),
        "{net}"
    );
    assert!(
        flat_net.contains(&flat(
            "fn fits_ring(value: &Ring) -> bool {\n    value.keys.len() <= crate::LIST_ITEMS_MAX\n}"
        )),
        "{net}"
    );
    assert!(
        flat_net.contains(&flat(
            "s: super::secrets::Secret,\n    ) -> Result<(), Refusal>;"
        )),
        "{net}"
    );
    assert_eq!(
        derive_of(net, "pub struct Ring"),
        "#[derive(Clone, PartialEq, Eq)]"
    );
}

/// Makes a fresh folder under the system temp folder for one load row.
/// Input: a name unique to the row. Output: the empty folder.
fn load_scratch(name: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("capgen-load-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).expect("the scratch folder is made");
    folder
}

#[test]
fn load_refuses_a_bad_stem_before_any_output() {
    let mut stems = vec!["Foo", "a-b", "a__b"];
    if cfg!(unix) {
        stems.push("a\nb");
    }
    for stem in stems {
        let folder = load_scratch("stem");
        fs::write(folder.join("good.cap"), "enum A { a }").expect("writes");
        fs::write(folder.join(format!("{stem}.cap")), "enum B { b }").expect("writes");
        let refusal = load(&folder).expect_err("a bad stem is refused");
        assert_eq!(refusal.code, "cap_stem", "{stem:?}");
        assert_eq!(refusal.file, format!("{stem}.cap"), "{stem:?}");
        fs::remove_dir_all(&folder).expect("the scratch folder is removed");
    }
}

#[cfg(unix)]
#[test]
fn load_refuses_a_symlink_and_a_fifo() {
    let folder = load_scratch("kind");
    let outside = load_scratch("kind-target");
    fs::write(outside.join("real.cap"), "enum A { a }").expect("writes");
    std::os::unix::fs::symlink(outside.join("real.cap"), folder.join("link.cap"))
        .expect("the symlink is made");
    let refusal = load(&folder).expect_err("a symlink is refused");
    assert_eq!(
        (refusal.code, refusal.file.as_str()),
        ("capgen_file_kind", "link.cap")
    );
    fs::remove_file(folder.join("link.cap")).expect("the symlink is removed");
    let made = std::process::Command::new("mkfifo")
        .arg(folder.join("pipe.cap"))
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let refusal = load(&folder).expect_err("a fifo is refused");
    assert_eq!(
        (refusal.code, refusal.file.as_str()),
        ("capgen_file_kind", "pipe.cap")
    );
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
    fs::remove_dir_all(&outside).expect("the scratch folder is removed");
}

#[test]
fn load_refuses_an_oversized_file_before_reading_it() {
    let folder = load_scratch("size");
    let mut over = vec![0xFF_u8; crazyagent_cap::SOURCE_BYTES_MAX + 1];
    over[0] = b'e';
    fs::write(folder.join("big.cap"), &over).expect("writes");
    let refusal = load(&folder).expect_err("an oversized file is refused");
    assert_eq!(
        (refusal.code, refusal.file.as_str()),
        ("cap_source_too_large", "big.cap")
    );
    fs::remove_file(folder.join("big.cap")).expect("removes");
    fs::create_dir(folder.join("dir.cap")).expect("the folder is made");
    let refusal = load(&folder).expect_err("a folder is refused");
    assert_eq!(
        (refusal.code, refusal.file.as_str()),
        ("capgen_file_kind", "dir.cap")
    );
    fs::remove_dir(folder.join("dir.cap")).expect("removes");
    let mut at_bound = b"enum A { a }".to_vec();
    at_bound.resize(crazyagent_cap::SOURCE_BYTES_MAX, b' ');
    fs::write(folder.join("edge.cap"), &at_bound).expect("writes");
    assert_eq!(load(&folder).expect("a file at the bound loads").len(), 1);
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
}

/// Finds a checked-in executable shell stub standing in for rustfmt, so no row writes and
/// then runs a program while another row spawns. Input: the stub's name. Output: its path.
#[cfg(unix)]
fn rustfmt_stub(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("fixture/rustfmt/{name}.sh"))
}

#[cfg(unix)]
#[test]
fn a_rustfmt_toml_in_the_working_folder_changes_nothing() -> Checked {
    let config = crate::rustfmt_config();
    assert!(config.is_file(), "{}", config.display());
    assert_eq!(read(&config)?, "");
    let echo = rustfmt_stub("echo");
    let args = crate::rustfmt_with(
        echo.as_os_str(),
        &config,
        "mod.rs",
        "pub mod host;\n",
        crate::RUSTFMT_DEADLINE,
    )
    .map_err(|error| format!("{error:?}"))?;
    let expected = format!(
        "--edition\n2024\n--emit\nstdout\n--config-path\n{}\n",
        config.display()
    );
    assert_eq!(args, expected);
    let missing = load_scratch("rustfmt-no-config").join("rustfmt.toml");
    let refused = crate::rustfmt_with(
        echo.as_os_str(),
        &missing,
        "mod.rs",
        "pub mod host;\n",
        crate::RUSTFMT_DEADLINE,
    )
    .unwrap_err();
    assert_eq!(refused.code, "capgen_rustfmt_missing");
    assert!(
        refused.detail.contains("rustfmt.toml"),
        "{}",
        refused.detail
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_hung_rustfmt_is_stopped_with_a_timeout() {
    let hung = rustfmt_stub("hung");
    let started = std::time::Instant::now();
    let refused = crate::rustfmt_with(
        hung.as_os_str(),
        &crate::rustfmt_config(),
        "mod.rs",
        "pub mod host;\n",
        std::time::Duration::from_secs(1),
    )
    .unwrap_err();
    assert_eq!(refused.code, "capgen_rustfmt_timeout");
    assert_eq!(refused.file, "mod.rs");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(crate::RUSTFMT_DEADLINE, std::time::Duration::from_secs(30));
}

#[cfg(unix)]
#[test]
fn an_empty_rustfmt_output_is_a_refusal() {
    let silent = rustfmt_stub("silent");
    let refused = crate::rustfmt_with(
        silent.as_os_str(),
        &crate::rustfmt_config(),
        "mod.rs",
        "pub mod host;\n",
        crate::RUSTFMT_DEADLINE,
    )
    .unwrap_err();
    assert_eq!(refused.code, "capgen_rustfmt_refused");
    assert_eq!(refused.detail, "empty output");
    let blank = crate::rustfmt_with(
        silent.as_os_str(),
        &crate::rustfmt_config(),
        "mod.rs",
        "\n",
        crate::RUSTFMT_DEADLINE,
    );
    assert_eq!(blank, Ok(String::new()));
}

#[test]
fn a_test_module_refuses_two_names_with_one_rust_form() {
    let source = "capability s.a_b() -> unit tier: t1 needs: s.x access: read words: \"w\"\n\
                  capability s.a.b() -> unit tier: t1 needs: s.x access: read words: \"w\"";
    let file = crazyagent_cap::parse_as("s", source).expect("parses");
    let refused = crate::rust::test_module("s", &file).unwrap_err();
    assert_eq!(refused.code, "capgen_name_collision");
    assert_eq!(refused.detail, "check_a_b_input");
}

#[cfg(unix)]
#[test]
fn an_entry_name_that_is_not_utf8_is_marked() {
    use std::os::unix::ffi::OsStrExt;
    assert_eq!(
        crate::entry_name(OsStr::new("mod.rs")),
        Ok("mod.rs".to_owned())
    );
    for bytes in [&b"a\xff"[..], &b"a\xfe"[..]] {
        assert_eq!(
            crate::entry_name(OsStr::from_bytes(bytes)),
            Err("a\u{fffd} (not utf-8)".to_owned())
        );
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn drift_reports_names_that_are_not_utf8_once() {
    use std::os::unix::ffi::OsStrExt;
    let folder = load_scratch("drift-not-utf8");
    let files = vec![("mod.rs".to_owned(), "pub mod a;\n".to_owned())];
    fs::write(folder.join("mod.rs"), "pub mod a;\n").expect("mod.rs writes");
    for bytes in [&b"a\xff"[..], &b"a\xfe"[..]] {
        fs::write(folder.join(OsStr::from_bytes(bytes)), "x").expect("the odd name writes");
    }
    assert_eq!(
        drift(&folder, &files),
        vec!["a\u{fffd} (not utf-8)".to_owned()]
    );
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
}

#[cfg(unix)]
#[test]
fn drift_reports_an_unreadable_folder() {
    use std::os::unix::fs::PermissionsExt;
    let folder = load_scratch("drift-unreadable");
    let files = vec![("mod.rs".to_owned(), "pub mod a;\n".to_owned())];
    fs::write(folder.join("mod.rs"), "pub mod a;\n").expect("mod.rs writes");
    let inner = folder.join("envelope");
    fs::create_dir(&inner).expect("the subfolder is made");
    fs::write(inner.join("stray.rs"), "x").expect("a stray file writes");
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o000)).expect("locks");
    let found = drift(&folder, &files);
    fs::set_permissions(&inner, fs::Permissions::from_mode(0o755)).expect("unlocks");
    assert_eq!(found, vec!["envelope (unreadable)".to_owned()]);
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
}

#[test]
fn write_restores_files_into_an_empty_expected_folder() {
    let folder = load_scratch("drift-empty-expected");
    let files = vec![
        ("envelope/mod.rs".to_owned(), "pub mod a;\n".to_owned()),
        ("mod.rs".to_owned(), "pub mod envelope;\n".to_owned()),
    ];
    fs::write(folder.join("mod.rs"), "pub mod envelope;\n").expect("mod.rs writes");
    fs::create_dir(folder.join("envelope")).expect("the expected folder is made");
    fs::create_dir(folder.join("stray")).expect("the stray folder is made");
    assert_eq!(
        drift(&folder, &files),
        vec!["envelope/mod.rs".to_owned(), "stray".to_owned()]
    );
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
}

#[test]
fn drift_reports_a_hand_written_file_beside_the_generated_ones() {
    let folder = load_scratch("drift-hand-written");
    let files = vec![("mod.rs".to_owned(), "pub mod a;\n".to_owned())];
    fs::write(folder.join("mod.rs"), "pub mod a;\n").expect("mod.rs writes");
    fs::write(folder.join("hand.rs"), "pub fn hand() {}\n").expect("the hand-written file writes");
    assert_eq!(drift(&folder, &files), vec!["hand.rs".to_owned()]);
    fs::remove_dir_all(&folder).expect("the scratch folder is removed");
}

/// The generated module of one stem. Inputs: the generated files and the stem. Output: the
/// module text; panics when it is missing.
fn module_of(files: &[(String, String)], stem: &str) -> String {
    files
        .iter()
        .find(|(path, _)| *path == format!("{stem}.rs"))
        .map(|(_, text)| text.clone())
        .unwrap_or_else(|| panic!("{stem}.rs is generated"))
}

#[test]
fn a_plugin_tier_stem_writes_serve_with_the_host_then_the_gateway_caller() {
    let files = rust(&parsed(&[(
        "echo",
        "capability echo.ping(n: u32) -> u32 tier: t1 needs: echo.call access: read words: \"w\"\n\
         capability echo.loud(n: u32) -> u32 tier: t2 needs: echo.call access: read words: \"w\"",
    )]))
    .expect("generates");
    let echo = module_of(&files, "echo");
    assert!(echo.contains("pub trait Serve {\n"), "{echo}");
    assert!(
        echo.contains(
            "    fn ping(&self, host: &dyn Host, caller: &'static str, n: u32) -> Result<u32, Refusal>;\n"
        ),
        "{echo}"
    );
    assert!(
        echo.contains(
            "    fn loud(&self, host: &dyn Host, caller: &'static str, n: u32) -> Result<u32, Refusal>;\n"
        ),
        "{echo}"
    );
    assert!(!echo.contains("trait Provide"), "{echo}");
    assert!(echo.contains(
        "pub fn ping(host: &dyn Host, n: u32) -> Result<u32, Refusal> {\n    host.echo_ping(n)\n}\n"
    ));
}

#[test]
fn a_kernel_stem_still_writes_provide_with_the_caller_first() {
    let files = rust(&parsed(&[(
        "clock",
        "capability clock.now() -> u64 tier: kernel needs: clock.read access: read words: \"w\"",
    )]))
    .expect("generates");
    let clock = module_of(&files, "clock");
    assert!(clock.contains("pub trait Provide {\n"), "{clock}");
    assert!(
        clock.contains("    fn now(&self, caller: &'static str) -> Result<u64, Refusal>;\n"),
        "{clock}"
    );
    assert!(!clock.contains("trait Serve"), "{clock}");
}

#[test]
fn capgen_stem_mixed_tiers() {
    let mixed = "capability mix.low() -> unit tier: t1 needs: mix.call access: read words: \"w\"\n\
                 capability mix.core() -> unit tier: kernel needs: mix.call access: read words: \"w\"";
    assert_eq!(refused(&[("mix", mixed)]), "capgen_stem_mixed_tiers");
    let file = crazyagent_cap::parse_as("mix", mixed).expect("parses");
    assert_eq!(
        rust_test_module("mix", &file).map_err(|error| error.code),
        Err("capgen_stem_mixed_tiers")
    );
}

#[test]
fn serve_is_a_reserved_name() {
    assert_eq!(
        refused(&[("s", "type Serve { a: u16 }")]),
        "capgen_reserved_name"
    );
}

#[test]
fn fixture_served_generates_the_checked_in_rust() {
    let loaded = load(&sdk("capgen/fixture_served")).expect("the fixture loads");
    let borrowed: Vec<(&str, File)> = loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect();
    let files = rust(&borrowed).expect("the fixture generates");
    for stem in ["clock", "echo", "tick"] {
        assert!(files.iter().any(|(path, _)| *path == format!("{stem}.rs")));
    }
    assert!(module_of(&files, "clock").contains("pub trait Provide {\n"));
    assert!(module_of(&files, "echo").contains("pub trait Serve {\n"));
    assert!(module_of(&files, "tick").contains("pub trait Serve {\n"));
    assert_eq!(
        drift(&sdk("rust/src/fixture_served"), &files),
        Vec::<String>::new()
    );
}

/// The batch enum takes the name `Emitted` in a stem's module, so a kind of that name is
/// refused rather than written twice.
#[test]
fn an_emitted_kind_named_like_the_batch_enum_is_refused() {
    assert_eq!(
        refused(&[(
            "s",
            "capability s.a() -> unit\n  tier: t1\n  needs: s.w\n  access: write words: \"w\"\n  emits: Emitted { at: u64 }\n"
        )]),
        "capgen_name_collision"
    );
}

/// The reviewed access of every shipped capability, sorted by name: a change of one word
/// here is a change of what the kernel lets a plugin call while it renders.
const SHIPPED_ACCESS: [(&str, Access); 342] = [
    ("agent_desk.accept", Access::Write),
    ("agent_desk.accept_unshown", Access::Write),
    ("agent_desk.activity", Access::Read),
    ("agent_desk.branches", Access::Read),
    ("agent_desk.changes", Access::Read),
    ("agent_desk.cleanup", Access::Read),
    ("agent_desk.commit_owner_files", Access::Write),
    ("agent_desk.counts", Access::Read),
    ("agent_desk.create_repository", Access::Write),
    ("agent_desk.diff", Access::Read),
    ("agent_desk.discard", Access::Write),
    ("agent_desk.finished", Access::Read),
    ("agent_desk.given", Access::Read),
    ("agent_desk.interrupt", Access::Write),
    ("agent_desk.landing", Access::Read),
    ("agent_desk.leftovers", Access::Read),
    ("agent_desk.list", Access::Read),
    ("agent_desk.open", Access::Write),
    ("agent_desk.output", Access::Read),
    ("agent_desk.remove", Access::Write),
    ("agent_desk.remove_leftover", Access::Write),
    ("agent_desk.repository", Access::Read),
    ("agent_desk.restart", Access::Write),
    ("agent_desk.restore", Access::Write),
    ("agent_desk.save_cleanup", Access::Write),
    ("agent_desk.save_landing", Access::Write),
    ("agent_desk.send", Access::Write),
    ("agent_desk.start", Access::Write),
    ("agent_desk.stop", Access::Write),
    ("agent_desk.undo", Access::Write),
    ("agent_desk.update", Access::Write),
    ("agents.accept", Access::Write),
    ("agents.accept_unshown", Access::Write),
    ("agents.activity", Access::Read),
    ("agents.branches", Access::Read),
    ("agents.changes", Access::Read),
    ("agents.cleanup", Access::Read),
    ("agents.commit_owner_files", Access::Write),
    ("agents.counts", Access::Read),
    ("agents.create_repository", Access::Write),
    ("agents.diff", Access::Read),
    ("agents.discard", Access::Write),
    ("agents.finished", Access::Read),
    ("agents.given", Access::Read),
    ("agents.interrupt", Access::Write),
    ("agents.landing", Access::Read),
    ("agents.leftovers", Access::Read),
    ("agents.list", Access::Read),
    ("agents.open", Access::Write),
    ("agents.output", Access::Read),
    ("agents.remove", Access::Write),
    ("agents.remove_leftover", Access::Write),
    ("agents.repository", Access::Read),
    ("agents.restart", Access::Write),
    ("agents.restore", Access::Write),
    ("agents.save_cleanup", Access::Write),
    ("agents.save_landing", Access::Write),
    ("agents.send", Access::Write),
    ("agents.sign_in", Access::Write),
    ("agents.sign_in_cancel", Access::Write),
    ("agents.sign_in_code", Access::Write),
    ("agents.sign_in_status", Access::Read),
    ("agents.sign_out", Access::Write),
    ("agents.start", Access::Write),
    ("agents.stop", Access::Write),
    ("agents.undo", Access::Write),
    ("agents.update", Access::Write),
    ("app_settings.check_update", Access::Write),
    ("app_settings.hide_guide", Access::Write),
    ("app_settings.lock_advanced", Access::Write),
    ("app_settings.remove_plugin", Access::Write),
    ("app_settings.save_notify", Access::Write),
    ("app_settings.save_profile", Access::Write),
    ("app_settings.save_quit", Access::Write),
    ("app_settings.save_when_off", Access::Write),
    ("app_settings.set_channel", Access::Write),
    ("app_settings.switch_plugin", Access::Write),
    ("app_settings.trust_plugin", Access::Write),
    ("app_settings.unlock_essential", Access::Write),
    ("context.add_item", Access::Write),
    ("context.bundle", Access::Read),
    ("context.default_process", Access::Read),
    ("context.delete_item", Access::Write),
    ("context.item", Access::Read),
    ("context.items", Access::Read),
    ("context.process_text", Access::Read),
    ("context.register_source", Access::Write),
    ("context.save_process_text", Access::Write),
    ("context.save_settings", Access::Write),
    ("context.search", Access::Read),
    ("context_rows.save_settings", Access::Write),
    ("context_rows.settings", Access::Read),
    ("context_rows.texts", Access::Read),
    ("editor.spawn", Access::Write),
    ("events.read", Access::Read),
    ("exec.read", Access::Read),
    ("exec.resize", Access::Write),
    ("exec.start", Access::Write),
    ("exec.stop", Access::Write),
    ("exec.write", Access::Write),
    ("folders.drop", Access::Write),
    ("folders.files", Access::Read),
    ("folders.found", Access::Read),
    ("folders.keep_found", Access::Write),
    ("folders.read", Access::Read),
    ("folders.shipped", Access::Write),
    ("fs.end_home_move", Access::Write),
    ("fs.move_home", Access::Write),
    ("fs.move_project", Access::Write),
    ("fs.watch_home", Access::Read),
    ("git_publish.attach", Access::Write),
    ("git_publish.commit", Access::Write),
    ("git_publish.drop", Access::Write),
    ("git_publish.inspect", Access::Read),
    ("git_publish.prepare", Access::Write),
    ("git_publish.scan", Access::Read),
    ("git_remote.clone", Access::Write),
    ("git_remote.keep_cli_token", Access::Write),
    ("git_remote.push", Access::Write),
    ("github.answer_prompt", Access::Write),
    ("github.cancel_sign_in", Access::Write),
    ("github.clone", Access::Write),
    ("github.clone_status", Access::Read),
    ("github.defaults", Access::Read),
    ("github.finish", Access::Write),
    ("github.owners", Access::Read),
    ("github.owners_load", Access::Write),
    ("github.prompt", Access::Read),
    ("github.prompt_load", Access::Write),
    ("github.publish", Access::Read),
    ("github.publish_approve", Access::Write),
    ("github.publish_continue", Access::Write),
    ("github.publish_discard", Access::Write),
    ("github.publish_exclude", Access::Write),
    ("github.publish_recheck", Access::Write),
    ("github.publish_start", Access::Write),
    ("github.repos", Access::Read),
    ("github.repos_load", Access::Write),
    ("github.rules", Access::Read),
    ("github.rules_load", Access::Write),
    ("github.run", Access::Write),
    ("github.save_defaults", Access::Write),
    ("github.save_token", Access::Write),
    ("github.set_rule", Access::Write),
    ("github.sign_in", Access::Write),
    ("github.sign_out", Access::Write),
    ("github.status", Access::Read),
    ("github.take", Access::Write),
    ("github.use_cli", Access::Write),
    ("harness.choose_path", Access::Write),
    ("harness.find", Access::Read),
    ("harness.list", Access::Read),
    ("harness.sign_in", Access::Write),
    ("harness.sign_in_cancel", Access::Write),
    ("harness.sign_in_code", Access::Write),
    ("harness.sign_in_status", Access::Read),
    ("harness.sign_out", Access::Write),
    ("harness.versions", Access::Read),
    ("installer.finish", Access::Write),
    ("installer.install", Access::Write),
    ("installer.install_many", Access::Write),
    ("installer.last", Access::Read),
    ("installer.queued", Access::Read),
    ("installer.run", Access::Write),
    ("installer.save_settings", Access::Write),
    ("installer.settings", Access::Read),
    ("installer.take", Access::Write),
    ("installer.update", Access::Write),
    ("landing.diff", Access::Read),
    ("mcp.add", Access::Write),
    ("mcp.approve", Access::Write),
    ("mcp.change", Access::Write),
    ("mcp.check", Access::Write),
    ("mcp.forget_secret", Access::Write),
    ("mcp.remove", Access::Write),
    ("mcp.restore_tools", Access::Write),
    ("mcp.save_secret", Access::Write),
    ("mcp.servers", Access::Read),
    ("mcp.set_on", Access::Write),
    ("mcp.switch_tool", Access::Write),
    ("mcp.tools", Access::Read),
    ("message_rows.delivered_into", Access::Write),
    ("message_rows.mark", Access::Write),
    ("message_rows.message", Access::Read),
    ("message_rows.outbox", Access::Read),
    ("message_rows.pending", Access::Read),
    ("message_rows.reply", Access::Write),
    ("message_rows.requeue_aborted", Access::Write),
    ("message_rows.requeue_dead", Access::Write),
    ("message_rows.send", Access::Write),
    ("message_rows.unread", Access::Read),
    ("message_rows.unseen", Access::Read),
    ("message_rows.withdraw", Access::Write),
    ("model.accounts", Access::Read),
    ("model.add", Access::Write),
    ("model.allow_spend", Access::Write),
    ("model.catalog", Access::Read),
    ("model.check", Access::Write),
    ("model.check_limits", Access::Write),
    ("model.limit_reads", Access::Read),
    ("model.local_models", Access::Write),
    ("model.money", Access::Read),
    ("model.pick", Access::Read),
    ("model.pools", Access::Read),
    ("model.profile", Access::Read),
    ("model.project_usage", Access::Read),
    ("model.provider_retry", Access::Read),
    ("model.ranking", Access::Read),
    ("model.remove", Access::Write),
    ("model.remove_pool", Access::Write),
    ("model.rename", Access::Write),
    ("model.resets", Access::Read),
    ("model.save_pool", Access::Write),
    ("model.schedule", Access::Read),
    ("model.set_live_master", Access::Write),
    ("model.set_money", Access::Write),
    ("model.set_plan", Access::Write),
    ("model.set_provider_retry", Access::Write),
    ("model.set_reset", Access::Write),
    ("model.set_strategy", Access::Write),
    ("model.spend_reset", Access::Write),
    ("model.spend_reset_now", Access::Write),
    ("model.usage", Access::Read),
    ("model.usage_table", Access::Read),
    ("model_rows.accounts", Access::Read),
    ("model_rows.choice", Access::Read),
    ("model_rows.usage", Access::Read),
    ("model_store.account", Access::Read),
    ("model_store.ask_limits", Access::Write),
    ("model_store.discard", Access::Write),
    ("model_store.discard_pool", Access::Write),
    ("model_store.insert", Access::Write),
    ("model_store.limit_reads", Access::Read),
    ("model_store.plans", Access::Read),
    ("model_store.pools", Access::Read),
    ("model_store.probe_local", Access::Write),
    ("model_store.project_usage", Access::Read),
    ("model_store.rename", Access::Write),
    ("model_store.request_reset", Access::Write),
    ("model_store.resets", Access::Read),
    ("model_store.save_pool", Access::Write),
    ("model_store.set_plan", Access::Write),
    ("model_store.set_reset", Access::Write),
    ("model_store.set_setting", Access::Write),
    ("model_store.settings", Access::Read),
    ("model_store.usage_table", Access::Read),
    ("net.request", Access::Write),
    ("process.install", Access::Write),
    ("programs.find", Access::Read),
    ("programs.pin", Access::Read),
    ("project_policy.choices", Access::Read),
    ("project_policy.get", Access::Read),
    ("project_policy.instruction_file", Access::Read),
    ("project_policy.placed_outside", Access::Read),
    ("project_policy.readme", Access::Read),
    ("project_policy.save", Access::Write),
    ("project_policy.save_full_access", Access::Write),
    ("project_policy.shell", Access::Read),
    ("project_rows.page", Access::Read),
    ("projects.adopt", Access::Write),
    ("projects.cards", Access::Read),
    ("projects.commands", Access::Read),
    ("projects.end_move", Access::Write),
    ("projects.found", Access::Read),
    ("projects.home", Access::Read),
    ("projects.list", Access::Read),
    ("projects.move_home", Access::Write),
    ("projects.move_project", Access::Write),
    ("projects.overview", Access::Read),
    ("projects.overview_accept", Access::Write),
    ("projects.overview_refresh", Access::Write),
    ("projects.overview_reject", Access::Write),
    ("projects.overview_save", Access::Write),
    ("projects.remove", Access::Write),
    ("projects.rename", Access::Write),
    ("projects.roadmap", Access::Read),
    ("projects.roadmap_accept", Access::Write),
    ("projects.roadmap_reject", Access::Write),
    ("projects.roadmap_status", Access::Read),
    ("projects.roadmap_status_refresh", Access::Write),
    ("projects.save_command_mode", Access::Write),
    ("projects.save_refresh", Access::Write),
    ("projects.save_setup", Access::Write),
    ("projects.setup", Access::Read),
    ("questions.answer", Access::Write),
    ("questions.ask", Access::Write),
    ("questions.counts", Access::Read),
    ("questions.dismiss", Access::Write),
    ("questions.dismiss_many", Access::Write),
    ("questions.list", Access::Read),
    ("questions.withdraw", Access::Write),
    ("sandbox.save_settings", Access::Write),
    ("sandbox.settings", Access::Read),
    ("secrets.find", Access::Write),
    ("secrets.forget", Access::Write),
    ("secrets.put_from_owner", Access::Write),
    ("service.install", Access::Write),
    ("service.repair", Access::Write),
    ("service.status", Access::Read),
    ("service.uninstall", Access::Write),
    ("settings.guide", Access::Read),
    ("settings.hide_guide", Access::Write),
    ("settings.lock_advanced", Access::Write),
    ("settings.notify", Access::Read),
    ("settings.plugin_review", Access::Read),
    ("settings.plugins", Access::Read),
    ("settings.profile", Access::Read),
    ("settings.quit", Access::Read),
    ("settings.remove_plugin", Access::Write),
    ("settings.save_notify", Access::Write),
    ("settings.save_profile", Access::Write),
    ("settings.save_quit", Access::Write),
    ("settings.save_when_off", Access::Write),
    ("settings.switch_plugin", Access::Write),
    ("settings.trust_plugin", Access::Write),
    ("settings.unlock_essential", Access::Write),
    ("setup.run", Access::Write),
    ("setup.skip", Access::Write),
    ("setup.skipped", Access::Read),
    ("setup.status", Access::Read),
    ("storage.get", Access::Read),
    ("storage.keys", Access::Read),
    ("storage.put", Access::Write),
    ("storage.remove", Access::Write),
    ("update.check", Access::Write),
    ("update.install", Access::Write),
    ("update.link_cli", Access::Write),
    ("update.progress", Access::Read),
    ("update.restart", Access::Write),
    ("update.restart_engine", Access::Write),
    ("update.set_channel", Access::Write),
    ("update.settings", Access::Read),
    ("workflow.block_done", Access::Write),
    ("workflow.cancel", Access::Write),
    ("workflow.dismiss", Access::Write),
    ("workflow.recovery", Access::Read),
    ("workflow.resume", Access::Write),
    ("workflow.retry", Access::Write),
    ("workflow.runs", Access::Read),
    ("workflow.start", Access::Write),
    ("workflow.status", Access::Read),
    ("workflow_graphs.load", Access::Read),
];

/// Lists every shipped capability with its declared access. Output: the pairs sorted by
/// name; panics when a shipped `.cap` file does not parse.
fn shipped_access() -> Vec<(String, Access)> {
    let loaded = load(&sdk("caps")).expect("every shipped cap parses with its access line");
    assert_eq!(loaded.len(), cap_stems().len());
    let mut shipped: Vec<(String, Access)> = loaded
        .iter()
        .flat_map(|(_, file)| file.capabilities.iter())
        .map(|capability| (capability.name.clone(), capability.access))
        .collect();
    shipped.sort_by(|left, right| left.0.cmp(&right.0));
    shipped
}

#[test]
fn the_generated_facts_carry_each_capabilitys_access() {
    let files = rust(&parsed(&[(
        "x",
        "capability x.look() -> unit\n  tier: t1\n  needs: x.read\n  access: read words: \"w\"\n\
         capability x.save() -> unit\n  tier: t1\n  needs: x.write\n  access: write words: \"w\"\n",
    )]))
    .expect("generates");
    let module = &files
        .iter()
        .find(|(path, _)| path == "x.rs")
        .expect("x.rs is generated")
        .1;
    assert!(
        module.contains("use crate::{Access, Capability, Refusal, Tier};\n"),
        "{module}"
    );
    assert!(
        module.contains(
            "pub const LOOK: Capability = Capability {\n    name: \"x.look\",\n    \
             tier: Tier::T1,\n    needs: \"x.read\",\n    access: Access::Read,\n    \
             emits: &[],\n};\n"
        ),
        "{module}"
    );
    assert!(
        module.contains(
            "pub const SAVE: Capability = Capability {\n    name: \"x.save\",\n    \
             tier: Tier::T1,\n    needs: \"x.write\",\n    access: Access::Write,\n    \
             emits: &[],\n};\n"
        ),
        "{module}"
    );
}

#[test]
fn every_shipped_capability_declares_its_access() {
    let shipped = shipped_access();
    assert_eq!(shipped.len(), SHIPPED_ACCESS.len());
    let loaded = load(&sdk("caps")).expect("the caps load");
    for capability in loaded.iter().flat_map(|(_, file)| file.capabilities.iter()) {
        assert!(
            capability.access == Access::Write || capability.emits.is_empty(),
            "{} reads but emits",
            capability.name
        );
    }
}

#[test]
fn the_shipped_capabilities_keep_their_reviewed_access() {
    let reviewed: Vec<(String, Access)> = SHIPPED_ACCESS
        .iter()
        .map(|(name, access)| ((*name).to_owned(), *access))
        .collect();
    assert_eq!(shipped_access(), reviewed);
}
