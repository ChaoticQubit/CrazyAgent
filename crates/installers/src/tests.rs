use super::*;
use kernel_processes::install::{
    InstallPaths, InstallRecipe, NPM, NPM_FLAGS_ALLOWED, TARGETS, Verb, steps, validate,
};
use std::ffi::OsString;

/// The macOS and Linux targets, which carry the pinned archives.
const UNIX_TARGETS: [&str; 4] = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
];

/// The Windows targets, where uv, Node and PowerShell are offered.
const WINDOWS_TARGETS: [&str; 2] = ["aarch64-pc-windows-msvc", "x86_64-pc-windows-msvc"];

/// Both verbs a recipe is asked for.
const VERBS: [Verb; 2] = [Verb::Install, Verb::Update];

/// Whether a text is a SHA-256 in lower-case hex. Input: the text. Output: the answer.
fn hex64(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Every recipe the table answers passes the kernel's validation: every installer but
/// PowerShell on macOS and Linux, and uv, Node and PowerShell on Windows, for either verb.
#[test]
fn every_pinned_recipe_passes_the_kernel_validation() {
    let on_windows = [Installer::Uv, Installer::Node, Installer::PowerShell];
    for installer in INSTALLERS {
        for verb in VERBS {
            for target in TARGETS {
                let offered = if WINDOWS_TARGETS.contains(&target) {
                    on_windows.contains(&installer)
                } else {
                    installer != Installer::PowerShell
                };
                let answer = recipe(installer, verb, target).map(|recipe| validate(&recipe));
                let wanted = if offered {
                    Ok(Ok(()))
                } else {
                    Err(UNAVAILABLE)
                };
                assert_eq!(answer, wanted, "{installer:?} {verb:?} {target}");
            }
        }
    }
}

/// Each target downloads uv and node with its own pinned hash, and the two Windows ones
/// PowerShell too.
#[test]
fn every_archive_target_has_a_pinned_hash() {
    assert_eq!(UNIX_TARGETS.len() + WINDOWS_TARGETS.len(), TARGETS.len());
    for target in TARGETS {
        for verb in VERBS {
            let Ok(InstallRecipe::UvRelease {
                sha256, target: at, ..
            }) = recipe(Installer::Uv, verb, target)
            else {
                panic!("uv on {target} is not a pinned release");
            };
            assert!(hex64(&sha256), "{target}");
            assert_eq!(at, target);
            let Ok(InstallRecipe::NodeArchive {
                sha256, target: at, ..
            }) = recipe(Installer::Node, verb, target)
            else {
                panic!("node on {target} is not a pinned archive");
            };
            assert!(hex64(&sha256), "{target}");
            assert_eq!(at, target);
        }
    }
    for (target, sha256) in POWERSHELL_SHA256 {
        assert!(WINDOWS_TARGETS.contains(&target));
        let wanted = InstallRecipe::PowershellArchive {
            version: "7.6.11".to_owned(),
            target: target.to_owned(),
            sha256: sha256.to_owned(),
        };
        let pinned = recipe(Installer::PowerShell, Verb::Install, target);
        assert_eq!(pinned, Ok(wanted));
    }
}

/// The Python tools are the reviewed packages, each with the lock that names it at that
/// version by hash, and the kernel's own bound holds every lock.
#[test]
fn every_python_tool_lock_pins_its_package_by_hash() {
    let pins: Vec<_> = TOOL_PINS
        .iter()
        .map(|pin| (pin.id, pin.package, pin.version, pin.python))
        .collect();
    assert_eq!(
        pins,
        [
            ("graphify", "graphifyy", "0.9.9", "3.12"),
            ("headroom", "headroom-ai", "0.41.0", "3.12"),
        ]
    );
    for pin in TOOL_PINS {
        let head = format!("{}=={} ", pin.package, pin.version);
        let line = pin.lock.lines().find(|line| line.starts_with(&head));
        assert!(line.is_some(), "{}", pin.package);
        assert!(pin.lock.contains("--hash=sha256:"), "{}", pin.package);
        assert_eq!(installer(pin.id).map(|_| ()), Ok(()));
        assert_eq!(tool_pin(pin.package), Some(&pin));
    }
    assert_eq!(tool_pin("graphify"), None);
}

/// context-mode is the reviewed release, named by the hash of its tarball and of its program,
/// and npm is asked for exactly that version with no script run.
#[test]
fn context_mode_is_pinned_by_version_tarball_and_program() {
    assert_eq!(installer("context-mode"), Ok(Installer::ContextMode));
    assert_eq!(
        (CONTEXT_MODE.version, CONTEXT_MODE.program),
        ("1.0.169", "cli.bundle.mjs")
    );
    assert_eq!(
        CONTEXT_MODE.integrity,
        "sha512-94JIaFuLjF9SO2BsGTrbGtyT44K95+9OC8BdbaL/UT76xOkanJLfUR5CzmNw+GELXZQqH4nBrKg9wjBnSFkVnQ=="
    );
    assert_eq!(
        CONTEXT_MODE.program_integrity,
        "sha512-JtyjW26+UfYxCH3Dvw55p7ZQCVoFaM/p6yt8fw4crItrGS6OTnJOmw3vP5r1OEup9SR5cbJtJI262EHdMm5HUA=="
    );
    for target in UNIX_TARGETS {
        let wanted = InstallRecipe::NpmGlobal {
            package: "context-mode".to_owned(),
            version: "1.0.169".to_owned(),
            verb: Verb::Install,
            flags: vec!["--ignore-scripts".to_owned()],
        };
        assert_eq!(
            recipe(Installer::ContextMode, Verb::Install, target),
            Ok(wanted)
        );
    }
}

/// The pinned versions and hashes are the reviewed values, and the two CLIs install their
/// exact npm package at npm's latest, so a pin change shows in review.
#[test]
fn the_pins_are_the_reviewed_versions() {
    assert_eq!(UV_VERSION, "0.13.5");
    assert_eq!(NODE_VERSION, "26.13.1");
    assert_eq!(CLAUDE_CODE_VERSION, "");
    assert_eq!(CODEX_VERSION, "");
    assert_eq!(
        UV_SHA256,
        [
            (
                "aarch64-apple-darwin",
                "743f85035a1996ecb350659e01cd9faea9709829be09b1b4b03c73eaf3c9cd73"
            ),
            (
                "x86_64-apple-darwin",
                "b0f52b0e3945b4107d89024ea38e625683011fbfc05a0d98f9fa2d6dcee28c66"
            ),
            (
                "aarch64-unknown-linux-gnu",
                "4bb69cf95ed13f23713bb7bc09f241896ea0c75b7c557e615a20604b82f9c403"
            ),
            (
                "x86_64-unknown-linux-gnu",
                "f68d291c75783122dad58ab77def0e13f3233f358731db5d6d7e8715603b928f"
            ),
            (
                "aarch64-pc-windows-msvc",
                "09f47edf90726084a70f9426f6e3ca4f46e9bf7cbf23b1716ec64d60b055fae3",
            ),
            (
                "x86_64-pc-windows-msvc",
                "a38b8d1902b7cfbc76b423ba1bb456f623f42064cdc72628b6075b89afd1019a",
            ),
        ]
    );
    assert_eq!(
        NODE_SHA256,
        [
            (
                "aarch64-apple-darwin",
                "aec2514ea1ceb2ba52455e9ec65986f6749a06dd759e5db2a72e6889668c9735"
            ),
            (
                "x86_64-apple-darwin",
                "82bb96078a24ca50b9c9a38f2379e6be6d87171fcd400fc14c8934b3bce96e2f"
            ),
            (
                "aarch64-unknown-linux-gnu",
                "80a330b35415382878df18d41afbd106ea89bfb3be0087d6608e289a14c5cc7d"
            ),
            (
                "x86_64-unknown-linux-gnu",
                "518674de2b621728a5e4486f5fb3b7d2900bb3cc4aa97969edaa463db99f9778"
            ),
            (
                "aarch64-pc-windows-msvc",
                "181ebe431b90787113a9e4fc80d38ce86d37888a353a0386de44d2872e48cb97",
            ),
            (
                "x86_64-pc-windows-msvc",
                "e2edda75bfb089654705cf65a13b58933bfd5f57148e8ebda916f58a2474f1f7",
            ),
        ]
    );
    assert_eq!(POWERSHELL_VERSION, "7.6.11");
    assert_eq!(
        POWERSHELL_SHA256,
        [
            (
                "aarch64-pc-windows-msvc",
                "ae726960c8259f5423cae95a2043c45550320077f4f24df5d75affc5f4d1e268",
            ),
            (
                "x86_64-pc-windows-msvc",
                "6be9b24d7675e053209e4c7a388f01524d95c8eb083523b45ee40523d91a463a",
            ),
        ]
    );
    for target in UNIX_TARGETS {
        let Ok(InstallRecipe::UvRelease { version, .. }) =
            recipe(Installer::Uv, Verb::Install, target)
        else {
            panic!("uv on {target}");
        };
        assert_eq!(version, UV_VERSION);
        let Ok(InstallRecipe::NodeArchive { version, .. }) =
            recipe(Installer::Node, Verb::Install, target)
        else {
            panic!("node on {target}");
        };
        assert_eq!(version, NODE_VERSION);
        for (installer, package) in [
            (Installer::ClaudeCode, "@anthropic-ai/claude-code"),
            (Installer::Codex, "@openai/codex"),
        ] {
            let Ok(InstallRecipe::NpmGlobal {
                package: named,
                version,
                ..
            }) = recipe(installer, Verb::Install, target)
            else {
                panic!("{installer:?} on {target}");
            };
            assert_eq!(named, package);
            assert_eq!(version, "");
        }
    }
}

/// An id outside the installers, and a target outside the kernel's list, are refused;
/// each known id reads as its installer.
#[test]
fn an_unknown_installer_or_target_is_refused() {
    for id in [
        "",
        "claude",
        "Codex",
        "brew",
        "uv ",
        "node\n",
        "claude-code@latest",
    ] {
        assert_eq!(installer(id).unwrap_err(), UNKNOWN, "{id:?}");
    }
    for (id, known) in [
        ("claude-code", Installer::ClaudeCode),
        ("codex", Installer::Codex),
        ("uv", Installer::Uv),
        ("node", Installer::Node),
        ("powershell", Installer::PowerShell),
    ] {
        assert_eq!(installer(id), Ok(known));
    }
    for target in [
        "",
        "riscv64gc-unknown-linux-gnu",
        "aarch64-apple-darwin ",
        "unknown",
    ] {
        assert_eq!(
            recipe(Installer::Uv, Verb::Install, target).unwrap_err(),
            TARGET_UNKNOWN,
            "{target:?}"
        );
    }
    assert_eq!(UNKNOWN, "installer_unknown");
    assert_eq!(TARGET_UNKNOWN, "installer_target_unknown");
    assert_eq!(UNAVAILABLE, "installer_unavailable");
    assert_eq!(PATH_INVALID, "installer_path_invalid");
    assert_eq!(OUTSIDE_ROOT, "installer_outside_root");
}

/// Only a program inside the 2.5 install root may be updated, read with every link and
/// `..` followed; a program outside it, a relative path and a missing one are refused.
#[test]
fn an_update_outside_the_2_5_install_root_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let base = folder.path().canonicalize().unwrap();
    let root = base.join("root");
    let outside = base.join("outside");
    std::fs::create_dir_all(root.join("bin")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let inside = root.join("bin").join("claude");
    let elsewhere = outside.join("claude");
    std::fs::write(&inside, b"").unwrap();
    std::fs::write(&elsewhere, b"").unwrap();
    assert_eq!(updatable(&inside, &root), Ok(inside.clone()));
    let dotted = root.join(".").join("bin").join(".").join("claude");
    assert_eq!(updatable(&dotted, &root), Ok(inside.clone()));
    assert_eq!(updatable(&elsewhere, &root).unwrap_err(), OUTSIDE_ROOT);
    let climbing = root
        .join("bin")
        .join("..")
        .join("..")
        .join("outside")
        .join("claude");
    assert_eq!(updatable(&climbing, &root).unwrap_err(), OUTSIDE_ROOT);
    assert_eq!(
        updatable(std::path::Path::new("bin/claude"), &root).unwrap_err(),
        PATH_INVALID
    );
    assert_eq!(
        updatable(&root.join("bin").join("missing"), &root).unwrap_err(),
        PATH_INVALID
    );
    assert_eq!(
        updatable(&inside, std::path::Path::new("root")).unwrap_err(),
        PATH_INVALID
    );
    #[cfg(unix)]
    {
        let link = root.join("bin").join("linked");
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert_eq!(updatable(&link, &root).unwrap_err(), OUTSIDE_ROOT);
    }
}

/// The npm recipes of both CLIs name their package at the pinned version with the asked
/// verb, and carry exactly `--ignore-scripts`, which is on the kernel's allowed list.
#[test]
fn the_npm_recipes_of_both_clis_carry_ignore_scripts() {
    for (installer, package, pinned) in [
        (
            Installer::ClaudeCode,
            "@anthropic-ai/claude-code",
            CLAUDE_CODE_VERSION,
        ),
        (Installer::Codex, "@openai/codex", CODEX_VERSION),
    ] {
        for target in UNIX_TARGETS {
            for verb in VERBS {
                let Ok(InstallRecipe::NpmGlobal {
                    package: named,
                    version,
                    verb: asked,
                    flags,
                }) = recipe(installer, verb, target)
                else {
                    panic!("{installer:?} on {target} is not an npm install");
                };
                assert_eq!(named, package);
                assert_eq!(version, pinned);
                assert_eq!(asked, verb);
                assert!(
                    flags
                        .iter()
                        .all(|flag| NPM_FLAGS_ALLOWED.contains(&flag.as_str())),
                    "{flags:?}"
                );
                assert_eq!(flags, vec![IGNORE_SCRIPTS.to_owned()]);
            }
        }
    }
}

/// Both CLIs run npm with `--ignore-scripts` exactly once in the argument vector the
/// kernel template builds, at every pinned target and for either verb, so no install
/// script of either CLI or of anything it depends on runs.
#[test]
fn each_cli_runs_npm_with_ignore_scripts_once() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path();
    let paths = InstallPaths {
        program: Some(root.join("node").join("bin").join(NPM)),
        npm_prefix: Some(root.join("npm")),
        ..InstallPaths::default()
    };
    for (installer, package) in [
        (Installer::ClaudeCode, "@anthropic-ai/claude-code"),
        (Installer::Codex, "@openai/codex"),
    ] {
        let want: Vec<OsString> = ["install", "-g", IGNORE_SCRIPTS, package]
            .into_iter()
            .map(OsString::from)
            .collect();
        for target in UNIX_TARGETS {
            for verb in VERBS {
                let pinned = recipe(installer, verb, target).unwrap();
                let built = steps(&pinned, &paths).unwrap();
                assert_eq!(built.len(), 1);
                assert_eq!(built[0].args, want, "{installer:?} {verb:?} {target}");
            }
        }
    }
}
