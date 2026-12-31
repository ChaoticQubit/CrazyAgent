use std::path::PathBuf;

use super::*;

/// Names a folder of the repository from capgen's own folder. Input: its path from the
/// repository root. Output: the folder.
fn repo(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .join(path)
}

/// Loads the checked-in `.cap` files. Output: each stem with its parsed file.
fn caps() -> Vec<(String, File)> {
    load(&repo("crates/sdk/caps")).expect("the caps load")
}

/// Borrows loaded files as the emitters take them. Input: the loaded files. Output: the
/// stems borrowed with cloned files.
fn borrowed(loaded: &[(String, File)]) -> Vec<(&str, File)> {
    loaded
        .iter()
        .map(|(stem, file)| (stem.as_str(), file.clone()))
        .collect()
}

/// A fresh plugins folder under the system temp folder holding the given manifests, plus a
/// stray file at each level. Inputs: a name unique to the row and (tier folder, plugin
/// folder, plugin.toml text) triples. Output: the folder.
fn plugins(name: &str, manifests: &[(&str, &str, &str)]) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("capgen-permissions-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("the plugins folder is made");
    fs::write(root.join(".DS_Store"), "x").expect("the stray file writes");
    for (tier, folder, text) in manifests {
        let dir = root.join(tier).join(folder);
        fs::create_dir_all(&dir).expect("the plugin folder is made");
        fs::write(root.join(tier).join(".DS_Store"), "x").expect("the stray file writes");
        fs::write(dir.join("plugin.toml"), text).expect("the manifest writes");
    }
    root
}

/// A plugin.toml text. Inputs: the id, the tier word and the permissions list text.
/// Output: the text.
fn manifest(plugin: &str, tier: &str, permissions: &str) -> String {
    format!(
        "plugin = \"{plugin}\"\ntier = \"{tier}\"\nkind = \"setting\"\nversion = 1\npermissions = {permissions}\n"
    )
}

/// Runs the permission emitter over the checked-in caps and a plugins folder that must be
/// refused. Input: the folder. Output: the refusal.
fn refused(plugins: &Path) -> CapgenError {
    let loaded = caps();
    match permissions(&borrowed(&loaded), plugins) {
        Ok(files) => panic!("generated, expected a refusal: {files:?}"),
        Err(error) => error,
    }
}

#[test]
fn permissions_rs_equals_capgen_output() {
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &repo("plugins")).expect("the tables generate");
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["permissions.rs"]
    );
    assert_eq!(
        drift(&repo("crates/kernel/plugin_host/src/generated"), &files),
        Vec::<String>::new()
    );
}

#[test]
fn the_permission_table_lists_every_capability() {
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &repo("plugins")).expect("the tables generate");
    let text = &files[0].1;
    let mut names: Vec<&str> = loaded
        .iter()
        .flat_map(|(_, file)| file.capabilities.iter().map(|c| c.name.as_str()))
        .collect();
    names.sort_unstable();
    let table = &text[..text
        .find("pub const EVENT_PERMISSIONS")
        .expect("the event permission table follows the permission table")];
    let listed: Vec<&str> = table
        .lines()
        .filter_map(|line| line.trim().strip_prefix("name: \""))
        .map(|rest| rest.trim_end_matches("\","))
        .collect();
    assert_eq!(listed, names);
    let flat: String = text.split_whitespace().collect();
    assert!(flat.contains(&format!("pubconstPERMISSIONS:[Permission;{}]", names.len())));
    assert!(flat.contains(
        "name:\"settings.save_quit\",tier:Tier::Kernel,needs:\"settings.write\",emits:&[\"AgentQuitSaved\"],"
    ));
    let bundled = ["t1", "t2", "t3"]
        .iter()
        .flat_map(|tier| {
            std::fs::read_dir(repo("plugins").join(tier)).expect("the tier folder reads")
        })
        .filter(|entry| {
            let folder = entry.as_ref().expect("the plugin folder reads").path();
            folder.join("plugin.toml").is_file()
        })
        .count();
    assert!(bundled > 0, "the bundled plugins are found");
    assert!(flat.contains(&format!("pubconstBUNDLED_GRANTS:[BundledGrant;{bundled}]")));
    assert!(flat.contains(
        "plugin:\"comms\",tier:Tier::T1,permissions:&[\"message_rows.read\",\"message_rows.write\"],essential:true,"
    ));
    assert!(flat.contains(
        "plugin:\"app-settings\",tier:Tier::T2,permissions:&[\"settings.write\",\"update.write\"],essential:true,"
    ));
}

#[test]
fn the_confirmed_table_lists_exactly_the_capabilities_with_a_confirm_line() {
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &repo("plugins")).expect("the tables generate");
    let text = &files[0].1;
    let mut marked: Vec<&str> = loaded
        .iter()
        .flat_map(|(_, file)| file.capabilities.iter())
        .filter(|capability| capability.confirm)
        .map(|capability| capability.name.as_str())
        .collect();
    marked.sort_unstable();
    let reviewed = [
        "agent_desk.accept_unshown",
        "agent_desk.commit_owner_files",
        "agent_desk.create_repository",
        "agent_desk.discard",
        "agent_desk.discard_without",
        "agent_desk.remove",
        "agent_desk.remove_leftover",
        "agent_desk.save_landing",
        "app_settings.remove_plugin",
        "app_settings.set_channel",
        "app_settings.switch_plugin",
        "app_settings.trust_plugin",
        "app_settings.unlock_essential",
        "editor.approve_extension",
        "github.clone",
        "github.publish_approve",
        "github.set_rule",
        "harness.choose_path",
        "harness.sign_in",
        "harness.sign_out",
        "mcp.approve",
        "model.allow_spend",
        "model.spend_reset",
        "packs.add_hooks",
        "packs.import_skills",
        "project_policy.save",
        "project_policy.save_full_access",
        "projects.end_move",
        "projects.move_home",
        "projects.move_project",
        "projects.overview_refresh",
        "projects.remove",
        "projects.roadmap_status_refresh",
        "questions.answer",
        "questions.dismiss",
        "questions.dismiss_many",
        "sandbox.save_settings",
        "service.install",
        "service.repair",
        "service.uninstall",
        "update.install",
        "update.link_cli",
        "update.restart",
        "update.restart_engine",
        "workflow.cancel",
        "workflow.dismiss",
        "workflow.retry",
        "workflow.start",
    ];
    assert_eq!(marked, reviewed);
    let flat: String = text.split_whitespace().collect();
    let quoted: Vec<String> = reviewed.iter().map(|name| format!("\"{name}\"")).collect();
    assert!(flat.contains(&format!(
        "pubconstCONFIRMED:[&str;{}]=[{},];",
        marked.len(),
        quoted.join(",")
    )));
}

#[test]
fn bundled_grants_are_sorted_by_plugin_id_whatever_the_folders() {
    let root = plugins(
        "sorted",
        &[
            ("t3", "b-plugin", &manifest("b-plugin", "t3", "[]")),
            (
                "t1",
                "c-plugin",
                &format!(
                    "{}capabilities = [\"agent_desk\", \"app_settings\", \"context\", \"github\", \"harness\", \"installer\", \"mcp\", \"memory\", \"model\", \"packs\", \"projects\", \"setup\", \"workflow\"]\n",
                    manifest("c-plugin", "t1", "[\"secrets.find\"]")
                ),
            ),
            (
                "t2",
                "a-plugin",
                &manifest("a-plugin", "t2", "[\"settings.write\"]"),
            ),
        ],
    );
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &root).expect("the tables generate");
    let text = &files[0].1;
    let ids: Vec<&str> = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("plugin: \""))
        .map(|rest| rest.trim_end_matches("\","))
        .collect();
    assert_eq!(ids, ["a-plugin", "b-plugin", "c-plugin"]);
    let flat: String = text.split_whitespace().collect();
    assert!(flat.contains("pubconstBUNDLED_GRANTS:[BundledGrant;3]"));
    assert!(flat.contains("plugin:\"b-plugin\",tier:Tier::T3,permissions:&[],essential:false,"));
    assert!(flat.contains(
        "plugin:\"c-plugin\",tier:Tier::T1,permissions:&[\"secrets.find\"],essential:false,capabilities:&[\"agent_desk\",\"app_settings\",\"context\",\"github\",\"harness\",\"installer\",\"mcp\",\"memory\",\"model\",\"packs\",\"projects\",\"setup\",\"workflow\",],"
    ));
    assert_eq!(flat.matches("capabilities:&[\"").count(), 1);
    fs::remove_dir_all(&root).expect("the folder is removed");
}

#[test]
fn a_bundled_plugin_outside_its_tier_folder_is_refused() {
    let root = plugins("tier", &[("t1", "p", &manifest("p", "t2", "[]"))]);
    let error = refused(&root);
    assert_eq!(error.code, "capgen_plugin_tier");
    assert!(
        Path::new(&error.file).ends_with("t1/p/plugin.toml"),
        "{error:?}"
    );
    fs::remove_dir_all(&root).expect("the folder is removed");
}

#[test]
fn a_bundled_plugin_named_unlike_its_folder_is_refused() {
    let root = plugins("folder", &[("t2", "p", &manifest("q", "t2", "[]"))]);
    assert_eq!(refused(&root).code, "capgen_plugin_folder");
    fs::remove_dir_all(&root).expect("the folder is removed");
}

#[test]
fn capgen_refuses_bundled_wasm_kind() {
    let text = "plugin = \"p\"\ntier = \"t2\"\nkind = \"wasm\"\nversion = 1\npermissions = []\nmodule = \"m.wasm\"\nfiles = [\"m.wasm\"]\n";
    let root = plugins("wasm", &[("t2", "p", text)]);
    let error = refused(&root);
    assert_eq!(error.code, "capgen_plugin_kind");
    assert_eq!(error.detail, "wasm");
    assert!(
        Path::new(&error.file).ends_with("t2/p/plugin.toml"),
        "{error:?}"
    );
    fs::remove_dir_all(&root).expect("the folder is removed");
}

#[test]
fn a_folder_outside_the_tier_folders_is_refused() {
    let root = plugins("kernel", &[("kernel", "p", &manifest("p", "t2", "[]"))]);
    assert_eq!(refused(&root).code, "capgen_plugin_tier");
    fs::remove_dir_all(&root).expect("the folder is removed");
}

#[test]
fn a_manifest_refusal_names_its_file_and_line() {
    let root = plugins("invalid", &[("t2", "p", &manifest("p", "t4", "[]"))]);
    let error = refused(&root);
    assert_eq!(error.code, "plugin_manifest_invalid");
    assert!(
        Path::new(&error.file).ends_with("t2/p/plugin.toml"),
        "{error:?}"
    );
    assert_eq!(error.detail, "line 2");
    fs::remove_dir_all(&root).expect("the folder is removed");
}

/// Every essential bundled code plugin is marked so in its own `plugin.toml`, and the
/// generated table carries each file's mark: exactly `agents`, `app-settings`, `comms`,
/// `context`, `harnesses`, `installers`, `model-access`, `projects` and `workflow`.
#[test]
fn every_essential_plugin_is_marked_in_its_plugin_file() {
    use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
    let essential: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.essential)
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(
        essential,
        [
            "agents",
            "app-settings",
            "comms",
            "context",
            "harnesses",
            "installers",
            "model-access",
            "projects",
            "workflow"
        ]
    );
    for grant in &BUNDLED_GRANTS {
        let dir = ["t1", "t2", "t3"]
            .iter()
            .map(|tier| repo("plugins").join(tier).join(grant.plugin))
            .find(|dir| dir.join("plugin.toml").is_file())
            .unwrap_or_else(|| panic!("no plugin folder for {}", grant.plugin));
        let read = kernel_plugin_host::manifest::read(&dir).expect("the bundled manifest reads");
        assert_eq!(read.essential, grant.essential, "{}", grant.plugin);
    }
}

/// A plugin-tier `echo` stem with one capability of the given tier. Input: the tier word.
/// Output: the `.cap` source.
fn echo(tier: &str) -> String {
    format!(
        "capability echo.ping(word: text) -> text\n  tier: {tier}\n  needs: echo.call\n  access: read words: \"w\"\n"
    )
}

/// A plugin.toml text that serves capability stems. Inputs: the id, the tier word and the
/// stems list text. Output: the text.
fn serving(plugin: &str, tier: &str, capabilities: &str) -> String {
    format!(
        "{}capabilities = {capabilities}\n",
        manifest(plugin, tier, "[]")
    )
}

/// Runs the permission emitter over in-test `.cap` sources and a plugins folder. Inputs: a
/// name unique to the row, the stems with sources and the manifests. Output: the result.
fn served(
    name: &str,
    sources: &[(&str, &str)],
    manifests: &[(&str, &str, &str)],
) -> Result<Vec<(String, String)>, CapgenError> {
    let files: Vec<(&str, File)> = sources
        .iter()
        .map(|(stem, source)| {
            (
                *stem,
                crazyagent_cap::parse_as(stem, source).expect("parses"),
            )
        })
        .collect();
    let root = plugins(&format!("served-{name}"), manifests);
    let result = permissions(&files, &root);
    fs::remove_dir_all(&root).expect("the folder is removed");
    result
}

/// The code a served-stem fault is refused with. Inputs: as [`served`]. Output: the code;
/// panics when the tables generate.
fn served_code(
    name: &str,
    sources: &[(&str, &str)],
    manifests: &[(&str, &str, &str)],
) -> &'static str {
    match served(name, sources, manifests) {
        Ok(files) => panic!("generated, expected a refusal: {files:?}"),
        Err(error) => error.code,
    }
}

#[test]
fn a_served_stem_is_written_into_its_providers_grant() {
    let echo = echo("t1");
    let files = served(
        "serves",
        &[("echo", &echo)],
        &[(
            "t1",
            "echo-plugin",
            &serving("echo-plugin", "t1", "[\"echo\"]"),
        )],
    )
    .expect("the tables generate");
    let flat: String = files[0].1.split_whitespace().collect();
    assert!(
        flat.contains(
            "plugin:\"echo-plugin\",tier:Tier::T1,permissions:&[],essential:false,capabilities:&[\"echo\"],"
        ),
        "{flat}"
    );
}

#[test]
fn a_net_section_is_written_into_the_host_capture_and_send_tables() {
    let text = format!(
        "{}[net]\nhosts = [\"api.example.com\", \"example.com\"]\n[net.capture]\n\"example.com\" = [\"access_token\"]\n[net.send]\naccess_token = {{ hosts = [\"api.example.com\"], keep_as = \"token\" }}\n",
        manifest("linked", "t2", "[\"net.request\"]")
    );
    let files = served("net", &[], &[("t2", "linked", &text)]).expect("the tables generate");
    let flat: String = files[0].1.split_whitespace().collect();
    for row in [
        "pubconstBUNDLED_HOSTS:[(&str,&[&str]);1]=[(\"linked\",&[\"api.example.com\",\"example.com\"])];",
        "[(\"linked\",\"example.com\",&[\"access_token\"])];",
        "[(\"linked\",\"access_token\",&[\"api.example.com\"],Some(\"token\"),)];",
    ] {
        assert!(flat.contains(row), "{row} in {flat}");
    }
}

#[test]
fn capgen_serves_unknown() {
    let echo = echo("t1");
    let code = served_code(
        "unknown",
        &[("echo", &echo)],
        &[("t1", "p", &serving("p", "t1", "[\"echo\", \"ghost\"]"))],
    );
    assert_eq!(code, "capgen_serves_unknown");
}

#[test]
fn capgen_served_twice() {
    let echo = echo("t1");
    let code = served_code(
        "twice",
        &[("echo", &echo)],
        &[
            ("t1", "p", &serving("p", "t1", "[\"echo\"]")),
            ("t1", "q", &serving("q", "t1", "[\"echo\"]")),
        ],
    );
    assert_eq!(code, "capgen_served_twice");
}

#[test]
fn capgen_serves_kernel() {
    let kernel = echo("kernel");
    let code = served_code(
        "kernel",
        &[("echo", &kernel)],
        &[("t1", "p", &serving("p", "t1", "[\"echo\"]"))],
    );
    assert_eq!(code, "capgen_serves_kernel");
}

#[test]
fn capgen_provider_tier() {
    let echo = echo("t1");
    let code = served_code(
        "tier",
        &[("echo", &echo)],
        &[("t2", "p", &serving("p", "t2", "[\"echo\"]"))],
    );
    assert_eq!(code, "capgen_provider_tier");
}

#[test]
fn capgen_unserved() {
    let echo = echo("t1");
    let code = served_code(
        "unserved",
        &[("echo", &echo)],
        &[("t1", "p", &manifest("p", "t1", "[]"))],
    );
    assert_eq!(code, "capgen_unserved");
}

#[test]
fn capgen_accepts_emits_on_a_served_stem() {
    let echo = "events \"e\"\ncapability echo.ping(word: text) -> text\n  tier: t1\n  needs: echo.call\n  access: write words: \"w\"\n  emits: EchoPinged { word: text }\n";
    served(
        "emits",
        &[("echo", echo)],
        &[("t1", "p", &serving("p", "t1", "[\"echo\"]"))],
    )
    .expect("a served stem may emit");
}

/// The stored kind `plugin.<id>.<Kind>` holds at most 64 bytes, so a served capability's
/// provider id and each Kind it emits hold at most 56 together: 56 generates, 57 is refused.
#[test]
fn manifest_and_capgen_refuse_id_plus_kind_over_56() {
    let plugin = "p".repeat(28);
    for (kind_len, refused) in [(28, false), (29, true)] {
        let kind = format!("N{}", "k".repeat(kind_len - 1));
        let source = note_emitting(&kind);
        let manifests = [("t1", plugin.as_str(), serving(&plugin, "t1", "[\"note\"]"))];
        let manifests: Vec<(&str, &str, &str)> = manifests
            .iter()
            .map(|(tier, plugin, text)| (*tier, *plugin, text.as_str()))
            .collect();
        let result = served(
            &format!("kind-{kind_len}"),
            &[("note", &source)],
            &manifests,
        );
        match refused {
            true => assert_eq!(
                result.err().map(|error| error.code),
                Some("capgen_emit_kind_too_long")
            ),
            false => assert!(result.is_ok(), "{kind_len}"),
        }
    }
}

/// A stem mixing a kernel and a plugin-tier capability is refused by the Rust checks the
/// permissions mode runs first, whether a plugin claims it or not.
#[test]
fn a_stem_mixing_kernel_and_plugin_tiers_is_refused_claimed_or_not() {
    let mixed = "capability mix.low(word: text) -> text\n  tier: t1\n  needs: mix.call\n  access: read words: \"w\"\n\
                 capability mix.core(word: text) -> text\n  tier: kernel\n  needs: mix.call\n  access: read words: \"w\"\n";
    assert_eq!(
        served_code(
            "mixed-claimed",
            &[("mix", mixed)],
            &[("t1", "p", &serving("p", "t1", "[\"mix\"]"))],
        ),
        "capgen_stem_mixed_tiers"
    );
    assert_eq!(
        served_code(
            "mixed-unclaimed",
            &[("mix", mixed)],
            &[("t1", "p", &manifest("p", "t1", "[]"))],
        ),
        "capgen_stem_mixed_tiers"
    );
}

/// The `.cap` sources of the served wiring rows: kernel `clock` and the served `echo` and
/// `tick`, as in `capgen/fixture_served`.
const WIRING_CAPS: [(&str, &str); 3] = [
    (
        "clock",
        "capability clock.now() -> u64\n  tier: kernel\n  needs: clock.read\n  access: read words: \"w\"\n",
    ),
    (
        "echo",
        "capability echo.ping(n: u32) -> u32\n  tier: t1\n  needs: echo.call\n  access: read words: \"w\"\n",
    ),
    (
        "tick",
        "capability tick.count() -> u32\n  tier: t1\n  needs: tick.read\n  access: read words: \"w\"\n",
    ),
];

/// A provider `Cargo.toml` naming the package in its `[package]` table. Input: the package
/// name. Output: the manifest text.
fn cargo_manifest(package: &str) -> String {
    format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n")
}

/// Runs the served wiring emitter over [`WIRING_CAPS`] and a plugins folder whose plugin
/// folders each hold the given `Cargo.toml` text. Inputs: a name unique to the row and
/// (plugin id, served stems list text, manifest text) triples, every plugin t1. Output:
/// the result.
fn wiring(
    name: &str,
    plugins_in: &[(&str, &str, String)],
) -> Result<Vec<(String, String)>, CapgenError> {
    let files: Vec<(&str, File)> = WIRING_CAPS
        .iter()
        .map(|(stem, source)| {
            (
                *stem,
                crazyagent_cap::parse_as(stem, source).expect("parses"),
            )
        })
        .collect();
    let texts: Vec<String> = plugins_in
        .iter()
        .map(|(plugin, stems, _)| serving(plugin, "t1", stems))
        .collect();
    let manifests: Vec<(&str, &str, &str)> = plugins_in
        .iter()
        .zip(&texts)
        .map(|((plugin, _, _), text)| ("t1", *plugin, text.as_str()))
        .collect();
    let root = plugins(&format!("wiring-{name}"), &manifests);
    for (plugin, _, text) in plugins_in {
        fs::write(root.join("t1").join(plugin).join("Cargo.toml"), text)
            .expect("the Cargo.toml writes");
    }
    let result = served_wiring(&files, &root);
    fs::remove_dir_all(&root).expect("the folder is removed");
    result
}

#[test]
fn a_fixture_plugins_folder_writes_one_field_per_served_stem_from_its_provider_crate() {
    let files = wiring(
        "fields",
        &[
            (
                "echo-plugin",
                "[\"echo\"]",
                cargo_manifest("crazyagent-plugin-echo-plugin"),
            ),
            (
                "tick-plugin",
                "[\"tick\"]",
                cargo_manifest("crazyagent-plugin-tick-plugin"),
            ),
        ],
    )
    .expect("the wiring generates");
    assert_eq!(
        files
            .iter()
            .map(|(path, _)| path.as_str())
            .collect::<Vec<_>>(),
        ["served.rs"]
    );
    let flat: String = files[0].1.split_whitespace().collect();
    assert!(
        flat.contains(
            "pubfnserved()->sdk_host::generated::Served<'static>{sdk_host::generated::Served{echo:&crazyagent_plugin_echo_plugin::ECHO,tick:&crazyagent_plugin_tick_plugin::TICK,}}"
        ),
        "{flat}"
    );
    assert_eq!(flat.matches(":&crazyagent_plugin_").count(), 2);
}

#[test]
fn capgen_provider_crate() {
    let line = "name = \"crazyagent-plugin-echo-plugin\"";
    for text in [
        cargo_manifest("crazyagent-plugin-other"),
        cargo_manifest("echo-plugin"),
        cargo_manifest("crazyagent-plugin-echo-plugin-extra"),
        format!("[package]\nname = \"other\"\n[dependencies]\n{line}\n"),
        format!("[package]\nname = \"other\"\n[lib]\n{line}\n"),
        format!("{line}\n[package]\nname = \"other\"\n"),
    ] {
        let error = wiring(
            "crate",
            &[
                ("echo-plugin", "[\"echo\"]", text.clone()),
                (
                    "tick-plugin",
                    "[\"tick\"]",
                    cargo_manifest("crazyagent-plugin-tick-plugin"),
                ),
            ],
        )
        .expect_err("a provider crate named unlike its plugin is refused");
        assert_eq!(error.code, "capgen_provider_crate", "{text}");
        assert!(
            Path::new(&error.file).ends_with("t1/echo-plugin/Cargo.toml"),
            "{error:?}"
        );
    }
}

/// A provider whose `plugin.toml` id breaks the plugin id grammar is refused by the
/// manifest reader before the served wiring splices the id into a Rust path, so no
/// `served.rs` is written.
#[test]
fn capgen_served_refuses_a_bad_plugin_id() {
    let error = wiring(
        "bad-id",
        &[(
            "Echo_Plugin",
            "[\"echo\"]",
            cargo_manifest("crazyagent-plugin-Echo_Plugin"),
        )],
    )
    .expect_err("a plugin id outside the grammar is refused");
    assert_eq!(error.code, "plugin_id_invalid", "{error:?}");
    assert!(
        Path::new(&error.file).ends_with("t1/Echo_Plugin/plugin.toml"),
        "{error:?}"
    );
}

/// The host's served wiring equals what capgen writes from the prod caps and plugins:
/// with no served stem no file is written and the folder is absent or empty; with one, the
/// folder holds exactly the generated `served.rs`.
#[test]
fn the_host_served_wiring_equals_capgen_output() {
    let loaded = caps();
    let files = served_wiring(&borrowed(&loaded), &repo("plugins")).expect("the wiring generates");
    let folder = repo("apps/host/src/generated_served");
    if files.is_empty() {
        assert!(
            !folder.exists() || drift(&folder, &files).is_empty(),
            "{}",
            folder.display()
        );
    } else {
        assert_eq!(
            files
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            ["served.rs"]
        );
        assert_eq!(drift(&folder, &files), Vec::<String>::new());
    }
}

/// Every stem a bundled grant serves has exactly one field in the generated wiring, taken
/// from the crate of the plugin the grant names, and no field comes from anywhere else.
#[test]
fn every_bundled_served_stem_has_one_field_from_its_provider_crate() {
    use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
    let loaded = caps();
    let files = served_wiring(&borrowed(&loaded), &repo("plugins")).expect("the wiring generates");
    let flat: String = files
        .iter()
        .map(|(_, text)| text.split_whitespace().collect::<String>())
        .collect();
    let mut stems = 0;
    for grant in &BUNDLED_GRANTS {
        let krate = format!("crazyagent_plugin_{}", grant.plugin.replace('-', "_"));
        for stem in grant.capabilities {
            let field = format!("{stem}:&{krate}::{},", stem.to_ascii_uppercase());
            assert_eq!(flat.matches(&field).count(), 1, "{field}");
            stems += 1;
        }
    }
    assert_eq!(flat.matches(":&crazyagent_plugin_").count(), stems);
}

/// Every bundled plugin that serves a stem is the host's dependency under its own crate
/// name, by one inline line pointing at its plugin folder with no `package =` rename, so
/// the ident the wiring names resolves to that folder's code and no other crate.
#[test]
fn every_host_plugin_dependency_points_at_its_provider_folder() {
    use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
    let host = fs::read_to_string(repo("apps/host/Cargo.toml")).expect("reads");
    let mut providers = 0;
    for grant in BUNDLED_GRANTS
        .iter()
        .filter(|grant| !grant.capabilities.is_empty())
    {
        let name = format!("crazyagent-plugin-{}", grant.plugin);
        let tier = format!("{:?}", grant.tier).to_ascii_lowercase();
        let want = format!(
            "{name} = {{ path = \"../../plugins/{tier}/{}\" }}",
            grant.plugin
        );
        let named: Vec<&str> = host
            .lines()
            .map(str::trim)
            .filter(|line| line.contains(&name))
            .collect();
        assert_eq!(named, [want.as_str()], "{name}");
        providers += 1;
    }
    let served = BUNDLED_GRANTS
        .iter()
        .filter(|grant| !grant.capabilities.is_empty())
        .count();
    assert_eq!(providers, served);
}

/// A served `note` stem whose one capability emits the given kind. Input: the kind.
/// Output: the `.cap` source.
fn note_emitting(kind: &str) -> String {
    format!(
        "events \"e\"\ncapability note.write(text: text) -> unit\n  tier: t1\n  needs: note.call\n  access: write words: \"w\"\n  emits: {kind} {{ text: text }}\n"
    )
}

#[test]
fn capgen_refuses_an_engine_kind_on_a_plugin_tier_capability() {
    assert_eq!(
        kernel_plugin_host::permission::ENGINE_PLUGIN_KINDS.len(),
        10
    );
    for kind in kernel_plugin_host::permission::ENGINE_PLUGIN_KINDS {
        let source = note_emitting(kind);
        let file = crazyagent_cap::parse_as("note", &source).expect("parses");
        let refused = rust(&[("note", file)]).expect_err("an engine kind is refused");
        assert_eq!(refused.code, "capgen_emits_engine_kind", "{kind}");
        assert_eq!(refused.detail, kind);
        let code = served_code(
            &format!("engine-{kind}"),
            &[("note", &source)],
            &[("t1", "p", &serving("p", "t1", "[\"note\"]"))],
        );
        assert_eq!(code, "capgen_emits_engine_kind", "{kind}");
    }
}

#[test]
fn capgen_accepts_emits_on_a_served_stem_in_the_permissions_mode() {
    let source = note_emitting("NoteWritten");
    let file = crazyagent_cap::parse_as("note", &source).expect("parses");
    assert!(rust(&[("note", file)]).is_ok());
    served(
        "emits-note",
        &[("note", &source)],
        &[("t1", "p", &serving("p", "t1", "[\"note\"]"))],
    )
    .expect("a served stem may emit");
}

/// A stem `note` with a t3 capability that emits and a t1 one that does not. Output: the
/// source.
fn note_mixed() -> &'static str {
    "events \"e\"\ncapability note.write(text: text) -> unit\n  tier: t3\n  needs: note.call\n  access: write words: \"w\"\n  emits: NoteWritten { text: text }\n\
     capability note.read(text: text) -> text\n  tier: t1\n  needs: note.read\n  access: read words: \"w\"\n"
}

#[test]
fn an_emitting_served_stem_gets_one_events_permission_at_its_highest_emitting_tier() {
    let quiet = "capability quiet.ping(word: text) -> text\n  tier: t1\n  needs: quiet.call\n  access: read words: \"w\"\n";
    let files = served(
        "events-table",
        &[("note", note_mixed()), ("quiet", quiet)],
        &[
            ("t1", "p", &serving("p", "t1", "[\"note\"]")),
            ("t1", "q", &serving("q", "t1", "[\"quiet\"]")),
        ],
    )
    .expect("the tables generate");
    let flat: String = files[0].1.split_whitespace().collect();
    let flat = flat.replace(",}", "}").replace(",]", "]");
    assert!(
        flat.contains(concat!(
            "pubconstEVENT_PERMISSIONS:[EventPermission;1]=",
            "[EventPermission{name:\"note.events\",stem:\"note\",tier:Tier::T3}];"
        )),
        "{flat}"
    );
    assert!(!flat.contains("quiet.events"));
}

#[test]
fn an_events_permission_for_a_stem_without_emits_is_refused() {
    let quiet = "capability quiet.ping(word: text) -> text\n  tier: t1\n  needs: quiet.call\n  access: read words: \"w\"\n";
    for wanted in ["[\"quiet.events\"]", "[\"ghost.events\"]"] {
        let code = served_code(
            &format!("events-{}", wanted.len()),
            &[("note", note_mixed()), ("quiet", quiet)],
            &[
                ("t1", "p", &serving("p", "t1", "[\"note\"]")),
                ("t1", "q", &serving("q", "t1", "[\"quiet\"]")),
                ("t3", "r", &manifest("r", "t3", wanted)),
            ],
        );
        assert_eq!(code, "capgen_events_unknown_stem", "{wanted}");
    }
}

/// A `.cap` source of stem `note`: one t1 capability that emits `NoteWritten`.
/// Output: the source.
fn note_source() -> String {
    "events \"e\"\ncapability note.write(text: text) -> unit\n  tier: t1\n  needs: note.call\n  access: write words: \"w\"\n  emits: NoteWritten { text: text }\n".to_owned()
}

/// A plugin.toml text of a t3 plugin holding permissions and subscribing. Inputs: the
/// id, the permissions list text and the subscriptions list text. Output: the text.
fn subscriber(plugin: &str, permissions: &str, subscribes: &str) -> String {
    format!(
        "{}subscribes = {subscribes}\n",
        manifest(plugin, "t3", permissions)
    )
}

#[test]
fn a_subscription_is_written_into_its_subscribers_grant() {
    let note = note_source();
    let files = served(
        "subscribes",
        &[("note", &note)],
        &[
            ("t1", "note-p", &serving("note-p", "t1", "[\"note\"]")),
            (
                "t3",
                "sub-p",
                &subscriber("sub-p", "[\"note.events\"]", "[\"note.NoteWritten\"]"),
            ),
        ],
    )
    .expect("the tables generate");
    let flat: String = files[0].1.split_whitespace().collect();
    assert!(
        flat.contains(
            "plugin:\"sub-p\",tier:Tier::T3,permissions:&[\"note.events\"],essential:false,capabilities:&[],subscribes:&[\"note.NoteWritten\"],"
        ),
        "{flat}"
    );
    assert!(
        flat.contains(
            "plugin:\"note-p\",tier:Tier::T1,permissions:&[],essential:false,capabilities:&[\"note\"],subscribes:&[],"
        ),
        "{flat}"
    );
}

#[test]
fn a_subscription_outside_the_grants_is_refused_by_capgen() {
    let note = note_source();
    let provider = serving("note-p", "t1", "[\"note\"]");
    let cases = [
        (
            "[\"note.call\"]",
            "[\"note.NoteWritten\"]",
            "subscribes_stem_not_granted",
        ),
        (
            "[]",
            "[\"note.NoteWritten\"]",
            "subscribes_stem_not_granted",
        ),
        (
            "[\"note.events\"]",
            "[\"note.NoteCleared\"]",
            "subscribes_kind_not_emitted",
        ),
    ];
    for (at, (permissions, subscribes, code)) in cases.into_iter().enumerate() {
        assert_eq!(
            served_code(
                &format!("subscribes-refused-{at}"),
                &[("note", &note)],
                &[
                    ("t1", "note-p", &provider),
                    ("t3", "sub-p", &subscriber("sub-p", permissions, subscribes)),
                ],
            ),
            code,
            "{permissions} {subscribes}"
        );
    }
}

/// The quoted texts of a generated table, in order: the text between `start` and the next
/// `];`, each `"..."` run without its quotes. Inputs: the generated file and the table's
/// opening words. Output: the texts.
fn quoted_in_table<'t>(text: &'t str, start: &str) -> Vec<&'t str> {
    let from = text
        .find(start)
        .unwrap_or_else(|| panic!("{start} is written"));
    let table = &text[from..];
    let table = &table[..table.find("];").expect("the table closes")];
    let body = &table[table.find('=').expect("the table is assigned")..];
    body.split('"').skip(1).step_by(2).collect()
}

/// The generated words table holds one row per capability and one per event permission,
/// sorted by name, each with words, so no permission reaches the owner without them.
#[test]
fn the_words_table_has_one_row_per_permission() {
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &repo("plugins")).expect("the tables generate");
    let text = &files[0].1;
    let mut names: Vec<String> = loaded
        .iter()
        .flat_map(|(_, file)| file.capabilities.iter().map(|c| c.name.clone()))
        .collect();
    let events = quoted_in_table(text, "pub const EVENT_PERMISSIONS");
    assert!(!events.is_empty(), "the workflow stem emits");
    names.extend(events.chunks(2).map(|pair| pair[0].to_owned()));
    names.sort_unstable();
    let rows = quoted_in_table(text, "pub const WORDS");
    assert_eq!(rows.len(), names.len() * 2, "one name and one text per row");
    let listed: Vec<&str> = rows.chunks(2).map(|pair| pair[0]).collect();
    assert_eq!(listed, names);
    for pair in rows.chunks(2) {
        assert!(!pair[1].trim().is_empty(), "{} has no words", pair[0]);
    }
    let flat: String = text.split_whitespace().collect();
    assert!(flat.contains(&format!("pubconstWORDS:[(&str,&str);{}]", names.len())));
}

/// The owner's words for withdrawing a question say what the grant can end: any open
/// question sent to the owner, by id, whoever asked it.
#[test]
fn the_withdraw_words_state_every_open_owner_question_it_can_end() {
    let loaded = caps();
    let files = permissions(&borrowed(&loaded), &repo("plugins")).expect("the tables generate");
    let rows = quoted_in_table(&files[0].1, "pub const WORDS");
    assert!(
        rows.chunks(2)
            .any(|pair| pair == ["message_rows.withdraw", "End any open question sent to you"])
    );
}

/// A served stem that emits has an event permission, so its `.cap` needs an `events` item
/// for the owner's words; an `events` item on a stem with no event permission is refused.
#[test]
fn an_emitting_stem_without_event_words_is_refused() {
    let saving = "capability echo.save(word: text) -> unit\n  tier: t1\n  needs: echo.call\n  \
                  access: write\n  words: \"Save a word\"\n  emits: Saved { word: text }\n";
    let manifests = [(
        "t1",
        "echo-plugin",
        serving("echo-plugin", "t1", "[\"echo\"]"),
    )];
    let manifests: Vec<(&str, &str, &str)> = manifests
        .iter()
        .map(|(tier, folder, text)| (*tier, *folder, text.as_str()))
        .collect();
    let code = served_code("no-event-words", &[("echo", saving)], &manifests);
    assert_eq!(code, "capgen_missing_event_words");
    let worded = format!("events \"Follow the words it saves\"\n{saving}");
    let files = served("event-words", &[("echo", worded.as_str())], &manifests)
        .expect("the tables generate");
    let rows = quoted_in_table(&files[0].1, "pub const WORDS");
    assert!(
        rows.chunks(2)
            .any(|pair| pair == ["echo.events", "Follow the words it saves"])
    );
    let quiet = "events \"Follow nothing\"\ncapability echo.ping(word: text) -> text\n  tier: t1\n  \
                 needs: echo.call\n  access: read\n  words: \"Echo a word\"\n";
    let code = served_code("stale-event-words", &[("echo", quiet)], &manifests);
    assert_eq!(code, "capgen_stale_event_words");
}
