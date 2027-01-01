use super::*;
use crate::gateway::{HostRefusals, bundled_grants};
use bus_gateway::{AllOn, Gateway, Grants};
use kernel_plugin_host::generated::permissions::BUNDLED_GRANTS;
use sdk::Tier;
use sdk::process::Provide;
use sdk_host::{Bound, Providers};
use std::sync::Mutex;

const HASH: &str = "743f85035a1996ecb350659e01cd9faea9709829be09b1b4b03c73eaf3c9cd73";

static SEEN: Mutex<Vec<Recipe>> = Mutex::new(Vec::new());

fn empty(installer: Installer) -> InstallRecipe {
    InstallRecipe {
        installer,
        name: String::new(),
        verb: None,
        version: None,
        target: None,
        python: None,
        lock: None,
        sha256: None,
        manager: None,
        args: Vec::new(),
        flags: Vec::new(),
    }
}

fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

/// One recipe per installer with exactly its used fields set, as the bundled pins and
/// manifests send them. No installer uses the flag list, so no recipe here sets it.
fn every_installer() -> Vec<InstallRecipe> {
    let download = |installer| InstallRecipe {
        version: some("0.13.5"),
        target: some("aarch64-apple-darwin"),
        sha256: some(HASH),
        ..empty(installer)
    };
    vec![
        download(Installer::UvRelease),
        download(Installer::NodeArchive),
        InstallRecipe {
            target: some("x86_64-pc-windows-msvc"),
            ..download(Installer::PowershellArchive)
        },
        InstallRecipe {
            name: "graphifyy".to_owned(),
            version: some("0.9.9"),
            ..empty(Installer::UvTool)
        },
        InstallRecipe {
            name: "openclaw-cli".to_owned(),
            verb: Some(InstallVerb::Update),
            ..empty(Installer::BrewFormula)
        },
        InstallRecipe {
            name: "codex".to_owned(),
            verb: Some(InstallVerb::Install),
            ..empty(Installer::BrewCask)
        },
        InstallRecipe {
            name: "openclaw".to_owned(),
            verb: Some(InstallVerb::Update),
            version: some("latest"),
            ..empty(Installer::NpmGlobal)
        },
        InstallRecipe {
            name: "astral-sh.uv".to_owned(),
            version: some("0.13.5"),
            ..empty(Installer::Winget)
        },
        InstallRecipe {
            name: "tmux".to_owned(),
            manager: Some(SystemManager::Dnf),
            ..empty(Installer::SystemPackage)
        },
        InstallRecipe {
            name: "codex".to_owned(),
            args: vec!["update".to_owned()],
            ..empty(Installer::SelfUpdate)
        },
    ]
}

/// Every field a recipe may carry, each set to a value its shape accepts.
fn with_field(recipe: &InstallRecipe, field: u16) -> InstallRecipe {
    let mut changed = recipe.clone();
    match field {
        NAME => changed.name = "x".to_owned(),
        VERB => changed.verb = Some(InstallVerb::Install),
        VERSION => changed.version = some("1.0"),
        TARGET => changed.target = some("aarch64-apple-darwin"),
        PYTHON => changed.python = some("3.12"),
        LOCK => changed.lock = some("x"),
        SHA256 => changed.sha256 = some(HASH),
        MANAGER => changed.manager = Some(SystemManager::AptGet),
        ARGS => changed.args = vec!["update".to_owned()],
        FLAGS => changed.flags = vec!["--ignore-scripts".to_owned()],
        _ => unreachable!("one field at a time"),
    }
    changed
}

fn without_field(recipe: &InstallRecipe, field: u16) -> InstallRecipe {
    let mut changed = recipe.clone();
    match field {
        NAME => changed.name = String::new(),
        VERB => changed.verb = None,
        VERSION => changed.version = None,
        TARGET => changed.target = None,
        PYTHON => changed.python = None,
        LOCK => changed.lock = None,
        SHA256 => changed.sha256 = None,
        MANAGER => changed.manager = None,
        ARGS => changed.args = Vec::new(),
        FLAGS => changed.flags = Vec::new(),
        _ => unreachable!("one field at a time"),
    }
    changed
}

const FIELDS: [u16; 10] = [
    NAME, VERB, VERSION, TARGET, PYTHON, LOCK, SHA256, MANAGER, ARGS, FLAGS,
];

fn recorded(recipe: &Recipe) -> Result<Ran, &'static str> {
    SEEN.lock().unwrap().push(recipe.clone());
    Ok(Ran {
        code: 0,
        output: b"done".to_vec(),
        env: Vec::new(),
    })
}

fn answered(_: &Recipe) -> Result<Ran, &'static str> {
    Ok(Ran {
        code: 0,
        output: b"done".to_vec(),
        env: Vec::new(),
    })
}

fn never_run(_: &Recipe) -> Result<Ran, &'static str> {
    panic!("no executor runs for a refused call")
}

/// Each installer's recipe with exactly its used fields maps and passes validation.
#[test]
fn every_installer_maps_with_its_used_fields() {
    for recipe in every_installer() {
        let mapped = kernel_recipe(&recipe);
        assert!(mapped.is_ok(), "{recipe:?}");
        assert_eq!(
            kernel_install::validate(&mapped.unwrap()),
            Ok(()),
            "{recipe:?}"
        );
    }
}

/// A field its installer does not use, set, is refused for every installer and field.
#[test]
fn an_unused_field_set_is_refused() {
    for recipe in every_installer() {
        let (used, _) = fields(recipe.installer);
        for field in FIELDS.into_iter().filter(|field| used & field == 0) {
            assert_eq!(
                kernel_recipe(&with_field(&recipe, field)),
                Err(TEMPLATE_MISMATCH),
                "{:?} field {field}",
                recipe.installer
            );
        }
    }
}

/// A field its installer needs, left unset, is refused for every installer and field.
#[test]
fn a_used_field_left_unset_is_refused() {
    for recipe in every_installer() {
        let (_, needed) = fields(recipe.installer);
        for field in FIELDS.into_iter().filter(|field| needed & field != 0) {
            assert_eq!(
                kernel_recipe(&without_field(&recipe, field)),
                Err(TEMPLATE_MISMATCH),
                "{:?} field {field}",
                recipe.installer
            );
        }
    }
}

/// A uv tool takes the app's own Python and lock, and a package the app does not pin has
/// none to take.
#[test]
fn a_uv_tool_takes_the_apps_lock_and_an_unpinned_package_is_refused() {
    let tool = |name: &str| InstallRecipe {
        name: name.to_owned(),
        version: some("0.9.9"),
        ..empty(Installer::UvTool)
    };
    let pin = installers::tool_pin("graphifyy").expect("the graphify pin");
    let Ok(Recipe::UvTool { python, lock, .. }) = kernel_recipe(&tool("graphifyy")) else {
        panic!("the pinned package maps");
    };
    assert_eq!((python.as_str(), lock.as_str()), (pin.python, pin.lock));
    assert_eq!(kernel_recipe(&tool("requests")), Err("installer_unpinned"));
}

/// An npm recipe with no version is the bare spec, the only used field left unset that
/// maps; an empty version is refused, so the bare spec has one form.
#[test]
fn an_npm_recipe_with_no_version_is_the_bare_spec() {
    let npm = InstallRecipe {
        name: "@openai/codex".to_owned(),
        verb: Some(InstallVerb::Update),
        ..empty(Installer::NpmGlobal)
    };
    assert_eq!(
        kernel_recipe(&npm),
        Ok(Recipe::NpmGlobal {
            package: "@openai/codex".to_owned(),
            version: String::new(),
            verb: kernel_install::Verb::Update,
            flags: vec![IGNORE_SCRIPTS.to_owned()],
        })
    );
    let blank = InstallRecipe {
        version: some(""),
        ..npm
    };
    assert_eq!(kernel_recipe(&blank), Err(TEMPLATE_MISMATCH));
}

/// The engine paths of one npm run, under a temporary folder so every path is absolute on
/// every OS and the program's file name is the npm the template accepts. Input: the folder.
/// Output: the paths.
fn npm_paths(root: &std::path::Path) -> kernel_install::InstallPaths {
    kernel_install::InstallPaths {
        program: Some(root.join("node").join("bin").join(kernel_install::NPM)),
        npm_prefix: Some(root.join("npm")),
        ..kernel_install::InstallPaths::default()
    }
}

/// Either CLI a call may name runs npm with `--ignore-scripts` exactly once in the argument
/// vector the kernel template builds, with no flag from the call, and the flag is on the
/// kernel's allowed list, so a mapped npm recipe always passes validation.
#[test]
fn each_cli_runs_npm_with_ignore_scripts_once() {
    assert!(kernel_install::NPM_FLAGS_ALLOWED.contains(&IGNORE_SCRIPTS));
    let folder = tempfile::tempdir().unwrap();
    let paths = npm_paths(folder.path());
    for package in ["@anthropic-ai/claude-code", "@openai/codex"] {
        let recipe = InstallRecipe {
            name: package.to_owned(),
            verb: Some(InstallVerb::Install),
            ..empty(Installer::NpmGlobal)
        };
        let mapped = kernel_recipe(&recipe).unwrap();
        assert_eq!(kernel_install::validate(&mapped), Ok(()));
        let built = kernel_install::steps(&mapped, &paths).unwrap();
        assert_eq!(built.len(), 1);
        let want: Vec<OsString> = ["install", "-g", IGNORE_SCRIPTS, package]
            .into_iter()
            .map(OsString::from)
            .collect();
        assert_eq!(built[0].args, want, "{package}");
    }
}

/// No flag a call sends reaches npm: the flag that turns scripts back on, its negation, the
/// forced flag itself, a duplicate, the vendor flag on the kernel's list and an argument
/// separator are each refused as a field no installer uses, before any executor runs.
#[test]
fn a_caller_flag_on_an_npm_install_is_refused() {
    let refusing = InstallCaps::with(never_run);
    for flags in [
        vec!["--ignore-scripts=false".to_owned()],
        vec!["--no-ignore-scripts".to_owned()],
        vec![IGNORE_SCRIPTS.to_owned()],
        vec![IGNORE_SCRIPTS.to_owned(), IGNORE_SCRIPTS.to_owned()],
        vec![
            IGNORE_SCRIPTS.to_owned(),
            "--ignore-scripts=false".to_owned(),
        ],
        vec!["--allow-scripts=openclaw".to_owned()],
        vec!["--foreground-scripts".to_owned()],
        vec!["--".to_owned()],
    ] {
        let recipe = InstallRecipe {
            name: "@openai/codex".to_owned(),
            verb: Some(InstallVerb::Install),
            flags: flags.clone(),
            ..empty(Installer::NpmGlobal)
        };
        assert_eq!(kernel_recipe(&recipe), Err(TEMPLATE_MISMATCH), "{flags:?}");
        assert_eq!(
            refusing.install("test-plugin", recipe),
            Err(Refusal::Rejected {
                code: TEMPLATE_MISMATCH.to_owned(),
            }),
            "{flags:?}"
        );
    }
}

/// A flag smuggled through an npm recipe's name or version is refused by the kernel's field
/// shapes, each with its own code, before any executor runs.
#[test]
fn a_flag_smuggled_through_a_name_or_version_is_refused() {
    let refusing = InstallCaps::with(never_run);
    let named = InstallRecipe {
        name: "--no-ignore-scripts".to_owned(),
        verb: Some(InstallVerb::Install),
        ..empty(Installer::NpmGlobal)
    };
    let versioned = InstallRecipe {
        name: "@openai/codex".to_owned(),
        verb: Some(InstallVerb::Install),
        version: some("--ignore-scripts=false"),
        ..empty(Installer::NpmGlobal)
    };
    for (recipe, code) in [
        (named, kernel_install::NAME_INVALID),
        (versioned, kernel_install::VERSION_INVALID),
    ] {
        let mapped = kernel_recipe(&recipe).unwrap();
        assert_eq!(kernel_install::validate(&mapped), Err(code), "{recipe:?}");
        assert_eq!(
            refusing.install("test-plugin", recipe),
            Err(Refusal::Rejected {
                code: code.to_owned(),
            })
        );
    }
}

/// No call reaches the npm run's environment: the recipe carries no environment field, and
/// the run the kernel template builds fixes its own prefix and nothing else, so no
/// `npm_config_ignore_scripts` of the call's making sits beside the flag.
#[test]
fn a_caller_cannot_reach_the_npm_run_environment() {
    let folder = tempfile::tempdir().unwrap();
    let paths = npm_paths(folder.path());
    let prefix = paths.npm_prefix.clone().unwrap().into_os_string();
    for version in [None, some("latest")] {
        let recipe = InstallRecipe {
            name: "@openai/codex".to_owned(),
            verb: Some(InstallVerb::Update),
            version,
            ..empty(Installer::NpmGlobal)
        };
        let mapped = kernel_recipe(&recipe).unwrap();
        let built = kernel_install::steps(&mapped, &paths).unwrap();
        assert_eq!(built[0].env, vec![("npm_config_prefix", prefix.clone())]);
    }
}

/// Only an npm install carries the host's flags: every other installer maps the fields its
/// call sends, and no other kind becomes an npm run.
#[test]
fn a_non_npm_install_keeps_the_callers_fields() {
    for recipe in every_installer() {
        let mapped = kernel_recipe(&recipe).unwrap();
        assert_eq!(
            matches!(mapped, Recipe::NpmGlobal { .. }),
            recipe.installer == Installer::NpmGlobal,
            "{recipe:?}"
        );
    }
    let update = InstallRecipe {
        name: "codex".to_owned(),
        args: vec!["update".to_owned()],
        ..empty(Installer::SelfUpdate)
    };
    assert_eq!(
        kernel_recipe(&update),
        Ok(Recipe::SelfUpdate {
            program: "codex".to_owned(),
            args: vec!["update".to_owned()],
        })
    );
}

/// The provider's npm rule is a runtime assertion: a mapped npm recipe that lost the flag
/// panics before the executor can run it.
#[test]
#[should_panic(expected = "--ignore-scripts")]
fn a_flagless_npm_recipe_trips_the_npm_rule() {
    scripts_off(&Recipe::NpmGlobal {
        package: "@openai/codex".to_owned(),
        version: String::new(),
        verb: kernel_install::Verb::Install,
        flags: Vec::new(),
    });
}

/// The executor gets the mapped recipe and nothing else from the call, so no field a plugin
/// sends picks a download source, an archive member or any path; an address in a recipe
/// field is refused before any executor runs.
#[test]
fn a_plugin_recipe_cannot_steer_source_or_member() {
    let steering = [
        InstallRecipe {
            version: some("0.13.5"),
            target: some("file:///tmp/evil.tar.gz"),
            sha256: some(HASH),
            ..empty(Installer::UvRelease)
        },
        InstallRecipe {
            version: some("0.13.5"),
            target: some("aarch64-apple-darwin"),
            sha256: some("https://example.test/uv.tar.gz"),
            ..empty(Installer::UvRelease)
        },
        InstallRecipe {
            version: some("../../uv"),
            target: some("aarch64-apple-darwin"),
            sha256: some(HASH),
            ..empty(Installer::NodeArchive)
        },
        InstallRecipe {
            name: "x".to_owned(),
            version: some("0.13.5"),
            target: some("aarch64-apple-darwin"),
            sha256: some(HASH),
            ..empty(Installer::UvRelease)
        },
    ];
    let refusing = InstallCaps::with(never_run);
    for recipe in steering {
        assert!(
            matches!(
                refusing.install("test-plugin", recipe.clone()),
                Err(Refusal::Rejected { .. })
            ),
            "{recipe:?}"
        );
    }
    SEEN.lock().unwrap().clear();
    let recipe = every_installer().remove(0);
    let provider = InstallCaps::with(recorded);
    assert!(provider.install("test-plugin", recipe.clone()).is_ok());
    assert_eq!(*SEEN.lock().unwrap(), vec![kernel_recipe(&recipe).unwrap()]);
}

/// With no executor registered, every recipe, valid or not, is refused and nothing runs.
#[test]
fn the_unregistered_provider_refuses_every_call() {
    let provider = InstallCaps::UNREGISTERED;
    for recipe in every_installer() {
        assert_eq!(
            provider.install("test-plugin", recipe),
            Err(Refusal::Failed {
                code: INSTALLER_MISSING.to_owned(),
            })
        );
    }
}

/// Every run value and engine value of at least `ENV_VALUE_MIN` bytes is redacted, and a
/// shorter one is kept.
#[test]
fn run_and_engine_values_are_redacted() {
    let ran = Ran {
        code: 1,
        output: b"key ghp_secret1 at /e/setup/npm, port 8080".to_vec(),
        env: vec![OsString::from("/e/setup/npm"), OsString::from("8080")],
    };
    let result = bounded(ran, &[OsString::from("ghp_secret1")]);
    assert_eq!(result.code, 1);
    assert_eq!(
        result.output,
        b"key [REDACTED] at [REDACTED], port 8080".to_vec()
    );
}

/// A path is hidden however a program writes it: as it is, with each backslash doubled as in
/// JSON, and with forward slashes as Node and npm do.
#[test]
fn a_hidden_path_is_hidden_in_every_way_it_is_written() {
    let text = concat!(
        r#"{"path":"C:\\Users\\Al Bo\\setup\\a"}, C:/Users/Al Bo/setup/b, "#,
        r"C:\Users\Al Bo\setup\c, C:\Users\d",
    );
    let ran = Ran {
        code: 1,
        output: text.into(),
        env: vec![r"C:\Users\Al Bo\setup".into()],
    };
    let shown = String::from_utf8(bounded(ran, &[]).output).expect("text");
    let wanted = concat!(
        r#"{"path":"[REDACTED]\\a"}, [REDACTED]/b, "#,
        r"[REDACTED]\c, C:\Users\d",
    );
    assert_eq!(shown, wanted);
}

/// An output read past `OUTPUT_MAX`, and one a redaction grows past it, are each cut to
/// `OUTPUT_MAX`.
#[test]
fn the_output_is_bounded_before_and_after_redaction() {
    let long = Ran {
        code: 0,
        output: vec![b'a'; exposure::OUTPUT_MAX + 7],
        env: Vec::new(),
    };
    assert_eq!(bounded(long, &[]).output.len(), exposure::OUTPUT_MAX);
    let value = "v".repeat(exposure::ENV_VALUE_MIN);
    let filled = format!("{value}|").repeat(exposure::OUTPUT_MAX / (exposure::ENV_VALUE_MIN + 1));
    let grows = Ran {
        code: 0,
        output: filled.into_bytes(),
        env: vec![OsString::from(&value)],
    };
    let output = bounded(grows, &[]).output;
    assert_eq!(output.len(), exposure::OUTPUT_MAX);
    assert!(
        !output
            .windows(value.len())
            .any(|window| window == value.as_bytes())
    );
}

/// An output of `length` bytes: `head`, then `x` filler, then `tail`. Inputs: the head,
/// the tail and the length. Output: the bytes.
fn filled(head: &str, tail: &str, length: usize) -> Vec<u8> {
    assert!(head.len() + tail.len() <= length);
    let mut output = head.as_bytes().to_vec();
    output.resize(length - tail.len(), b'x');
    output.extend_from_slice(tail.as_bytes());
    output
}

/// A full kept tail that opens with the end of a run value, cut off by the kernel, hides
/// that end.
#[test]
fn a_value_cut_at_the_front_of_a_full_output_is_hidden() {
    let ran = Ran {
        code: 0,
        output: filled("run-value-1 done", "", exposure::OUTPUT_MAX),
        env: vec![OsString::from("SECRET-run-value-1")],
    };
    let output = bounded(ran, &[]).output;
    assert!(output.starts_with(b"[REDACTED] done"));
    assert!(!output.windows(11).any(|window| window == b"run-value-1"));
}

/// An output read past `OUTPUT_MAX` whose read edge cuts an engine value hides the start
/// of that value.
#[test]
fn a_value_cut_at_the_read_edge_is_hidden() {
    let mut output = filled("", "", exposure::OUTPUT_MAX - 6);
    output.extend_from_slice(b"ENGINE-token-abcdef");
    let ran = Ran {
        code: 0,
        output,
        env: Vec::new(),
    };
    let output = bounded(ran, &[OsString::from("ENGINE-token-abcdef")]).output;
    assert!(output.len() <= exposure::OUTPUT_MAX);
    assert!(!output.windows(6).any(|window| window == b"ENGINE"));
}

/// A value whose cut end opens the output, followed at once by a whole value that starts
/// inside that end, is hidden whole: no byte of either is left beside the marker.
#[test]
fn a_whole_value_inside_a_cut_end_is_hidden_with_it() {
    let ran = Ran {
        code: 0,
        output: filled("ols/bin/python3 ok", "", exposure::OUTPUT_MAX),
        env: vec![
            OsString::from("/opt/tools/bin"),
            OsString::from("/bin/python3"),
        ],
    };
    let output = bounded(ran, &[]).output;
    assert!(output.starts_with(b"[REDACTED] ok"), "{:?}", &output[..16]);
}

/// A short output that ends with the start of a run value, as a pipe taken before its end
/// leaves it, hides that start.
#[test]
fn a_value_cut_at_the_back_of_a_short_output_is_hidden() {
    let ran = Ran {
        code: 1,
        output: b"installing with SECRET-r".to_vec(),
        env: vec![OsString::from("SECRET-run-value-1")],
    };
    assert_eq!(
        bounded(ran, &[]).output,
        b"installing with [REDACTED]".to_vec()
    );
}

/// The back edge is always taken as cut, so even one closing byte that starts a value is
/// redacted: an output ending in `/` is marked when a value starts with `/`.
#[test]
fn one_closing_byte_that_starts_a_value_is_redacted() {
    let ran = Ran {
        code: 0,
        output: b"installed to /".to_vec(),
        env: vec![OsString::from("/e/setup/npm")],
    };
    assert_eq!(
        bounded(ran, &[]).output,
        b"installed to [REDACTED]".to_vec()
    );
}

/// An output shorter than a full tail was not cut at its front, so text that matches the
/// end of a value there stays, and a whole value is still redacted.
#[test]
fn an_uncut_front_stays_and_a_whole_value_is_redacted() {
    let ran = Ran {
        code: 0,
        output: filled(
            "run-value-1 then SECRET-run-value-1 end",
            "",
            exposure::OUTPUT_MAX - 1,
        ),
        env: vec![OsString::from("SECRET-run-value-1")],
    };
    let output = bounded(ran, &[]).output;
    assert!(output.starts_with(b"run-value-1 then [REDACTED] end"));
    assert_eq!(output.len(), exposure::OUTPUT_MAX - 1 - 18 + 10);
}

/// RN8: of the bundled plugins only the installers plugin holds `process.install`.
#[test]
fn only_the_installers_plugin_holds_process_install() {
    let holders: Vec<&str> = BUNDLED_GRANTS
        .iter()
        .filter(|grant| grant.permissions.contains(&process::INSTALL.needs))
        .map(|grant| grant.plugin)
        .collect();
    assert_eq!(holders, ["installers"]);
}

/// A bundled plugin without the grant calling `process.install` is refused by the gateway and
/// logged once, and the provider is never reached.
#[test]
fn a_bundled_plugin_without_the_grant_calling_process_install_is_refused_and_logs_one_call_refused()
{
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(bundled_grants(), &refusals, &AllOn);
    let provider = InstallCaps::with(never_run);
    let providers = Providers {
        process: &provider,
        ..Providers::NONE
    };
    let plugin = BUNDLED_GRANTS[0].plugin;
    let host = Bound::new(gateway.bind(plugin), &providers);
    let result = process::install(&host, every_installer().remove(0));
    assert_eq!(
        result,
        Err(Refusal::NotGranted {
            capability: process::INSTALL.name,
            needs: process::INSTALL.needs,
        })
    );
    assert_eq!(refusals.count(plugin), 1);
}

/// A test grant table holding `process.install` reaches the provider, and the plugin gets
/// the executor's bounded result.
#[test]
fn a_test_grant_table_reaches_the_install_provider() {
    let grants = Grants::new(&[("installer-test", Tier::T1, &["process.install"])]).unwrap();
    let refusals = HostRefusals::new();
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let provider = InstallCaps::with(answered);
    let providers = Providers {
        process: &provider,
        ..Providers::NONE
    };
    let host = Bound::new(gateway.bind("installer-test"), &providers);
    assert_eq!(
        process::install(&host, every_installer().remove(3)),
        Ok(InstallResult {
            code: 0,
            output: b"done".to_vec(),
        })
    );
    assert_eq!(refusals.count("installer-test"), 0);
}

/// A fixed engine value whose first byte equals the output's last byte redacts that
/// one-byte tail through the provider: the back edge keeps the kernel's fail-safe rule.
#[test]
fn a_fixed_engine_value_redacts_a_one_byte_tail_through_the_provider() {
    let provider = InstallCaps::with_engine(answered, || vec![OsString::from("eyJ-row-token")]);
    assert_eq!(
        provider.install("test-plugin", every_installer().remove(3)),
        Ok(InstallResult {
            code: 0,
            output: b"don[REDACTED]".to_vec(),
        })
    );
}

/// An empty engine set keeps the same output whole, whatever the process environment
/// holds: the provider redacts against its own set, never the runner's.
#[test]
fn an_empty_engine_set_keeps_a_one_byte_tail_through_the_provider() {
    let provider = InstallCaps::with_engine(answered, Vec::new);
    assert_eq!(
        provider.install("test-plugin", every_installer().remove(3)),
        Ok(InstallResult {
            code: 0,
            output: b"done".to_vec(),
        })
    );
}

static COUNTS: std::sync::OnceLock<Installs> = std::sync::OnceLock::new();

fn seen_running(recipe: &Recipe) -> Result<Ran, &'static str> {
    assert_eq!(COUNTS.get().expect("set").running(), 1);
    answered(recipe)
}

#[test]
fn a_running_install_is_counted_and_none_starts_once_the_host_stops() {
    let installs = COUNTS.get_or_init(Installs::default);
    let caps = Counted(InstallCaps::with(seen_running), installs);
    let recipe = every_installer().remove(0);
    process::Provide::install(&caps, "installers", recipe.clone()).expect("ran");
    assert_eq!(installs.running(), 0);
    let held = installs.begin(Task::Installs).expect("open");
    let refuse = |running| match running {
        0 => Ok(()),
        _ => Err(Refusal::Failed {
            code: "agents_running".into(),
        }),
    };
    installs.close(refuse).expect_err("one runs");
    assert!(!installs.closing());
    drop(held);
    installs.close(refuse).expect("closed");
    assert_eq!(
        process::Provide::install(&caps, "installers", recipe),
        Err(Refusal::Failed {
            code: "install_host_stopping".into()
        })
    );
}
