use std::fs;
use std::path::PathBuf;
use std::process::Command;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use installers::NpmPin;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha512};

use super::*;
use crate::sdk_install::IGNORE_SCRIPTS;
use crate::sdk_install::context_mode::{self, SHELF, install_whole};
use crate::sdk_install::windows::tests::Case;
use crate::sdk_install::windows::{self, STAGING};

const TARGET: &str = "x86_64-pc-windows-msvc";
const CLAUDE: &str = "@anthropic-ai/claude-code";
const CODEX: &str = "@openai/codex";

/// A stand-in for npm's script: it writes what it was told to `told.json` in the install home,
/// then does what `plan.json` there says: a text, a copy or a link for each path in the prefix.
const SCRIPT_TEXT: &str = r#"
const fs = require("node:fs");
const path = require("node:path");
const home = process.env.USERPROFILE;
const args = process.argv.slice(2);
fs.writeFileSync(path.join(home, "told.json"), JSON.stringify({ args, env: process.env }));
const plan = JSON.parse(fs.readFileSync(path.join(home, "plan.json"), "utf8"));
const at = args.indexOf("--prefix");
const into = at < 0 ? process.env.npm_config_prefix : args[at + 1];
for (const [name, made] of Object.entries(plan.files)) {
  const file = path.join(into, name);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  if (typeof made === "string") fs.writeFileSync(file, made);
  else if (made.copy) fs.copyFileSync(made.copy, file);
  else fs.symlinkSync(made.aims, file);
}
process.stderr.write(plan.says);
process.exitCode = plan.code;
"#;

/// The real node of this computer.
fn real_node() -> PathBuf {
    let told = Command::new("node")
        .args(["-p", "process.execPath"])
        .output();
    let told = String::from_utf8(told.expect("node runs").stdout).expect("text");
    PathBuf::from(told.trim())
}

/// Lays the app's own Node with the stand-in as its npm. Input: the case.
fn lay_node(case: &Case) {
    let node = case.setup.join("node");
    let script = node.join(SCRIPT);
    fs::create_dir_all(script.parent().expect("a folder")).expect("Node's folder");
    fs::write(script, SCRIPT_TEXT).expect("the script");
    let program = node.join(NODE);
    #[cfg(windows)]
    fs::copy(real_node(), program).expect("node.exe");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let line = format!("#!/bin/sh\nexec '{}' \"$@\"\n", real_node().display());
        fs::write(&program, line).expect("node.exe");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("its mode");
    }
}

fn case() -> Case {
    let case = Case::new();
    lay_node(&case);
    case
}

fn cli(package: &str, verb: Verb) -> Recipe {
    Recipe::NpmGlobal {
        package: package.to_owned(),
        version: String::new(),
        verb,
        flags: vec![IGNORE_SCRIPTS.to_owned()],
    }
}

fn plan(case: &Case, files: &Value, code: u32, says: &str) {
    let plan = json!({ "files": files, "code": code, "says": says });
    let at = case.layout.setup().home.join("plan.json");
    fs::write(at, plan.to_string()).expect("the plan");
}

fn told(case: &Case) -> Value {
    let at = case.layout.setup().home.join("told.json");
    serde_json::from_slice(&fs::read(at).expect("npm ran")).expect("JSON")
}

fn run(case: &Case, package: &str, verb: Verb) -> Result<(u32, String), &'static str> {
    let npm = npm(&case.setup)?;
    install_cli(&case.layout.setup(), &npm, TARGET, &cli(package, verb))
        .map(|ran| (ran.code, String::from_utf8(ran.output).expect("text")))
}

fn done() -> Result<(u32, String), &'static str> {
    Ok((0, "installed".to_owned()))
}

/// A native program of the least size one can have, telling its release.
fn native(release: &str) -> String {
    format!("{release:<5000}")
}

/// What npm lays for Claude Code of a release.
fn claude_files(release: &str) -> Value {
    let top = format!("node_modules/{CLAUDE}");
    let platform = format!("{CLAUDE}-win32-x64");
    json!({
        format!("{top}/package.json"): json!({
            "name": CLAUDE,
            "version": release,
            "bin": { "claude": "bin/claude.exe" },
            "optionalDependencies": { &platform: release },
        }).to_string(),
        format!("{top}/bin/claude.exe"): "a placeholder",
        format!("{top}/node_modules/{platform}/package.json"):
            json!({ "name": platform, "version": release }).to_string(),
        format!("{top}/node_modules/{platform}/claude.exe"): native(release),
    })
}

fn codex_top() -> String {
    format!("node_modules/{CODEX}/node_modules/{CODEX}-win32-x64")
}

/// What npm lays for Codex of a release.
fn codex_files(release: &str) -> Value {
    let top = codex_top();
    json!({
        format!("node_modules/{CODEX}/package.json"):
            json!({ "name": CODEX, "version": release }).to_string(),
        format!("node_modules/{CODEX}/bin/codex.js"): "a launcher",
        format!("{top}/package.json"):
            json!({ "name": CODEX, "version": format!("{release}-win32-x64") }).to_string(),
        format!("{top}/vendor/{TARGET}/bin/codex.exe"): native(release),
        format!("{top}/vendor/{TARGET}/codex-path/rg.exe"): "beside it",
    })
}

/// The release the program of a tool tells, from the folder agents find it in.
fn found(case: &Case, program: &str) -> Option<String> {
    let at = cli_folders(&case.setup, TARGET)
        .into_iter()
        .map(|folder| folder.join(program))
        .find(|at| at.is_file())?;
    let text = fs::read_to_string(at).expect("the program");
    Some(text.trim_end().to_owned())
}

type Files = fn(&str) -> Value;

const TOOLS: [(&str, &str, &str, Files); 2] = [
    (CLAUDE, "claude-code", "claude.exe", claude_files),
    (CODEX, "codex", "codex.exe", codex_files),
];

/// Each tool arrives whole in a folder of its own and its native program is found there, and an
/// update takes its place, each with its release written beside the program; nothing else is left.
#[test]
fn each_tool_arrives_whole_and_its_own_program_is_found() {
    for (package, folder, program, files) in TOOLS {
        let case = case();
        assert_eq!(found(&case, program), None);
        for (release, verb) in [("1.0.1", Verb::Install), ("1.0.2", Verb::Update)] {
            plan(&case, &files(release), 0, "a warning");
            assert_eq!(run(&case, package, verb), done(), "{package} {release}");
            assert_eq!(found(&case, program).as_deref(), Some(release));
            let versions: Vec<String> = cli_folders(&case.setup, TARGET)
                .iter()
                .filter_map(|folder| windows::written_version(&folder.join(program)))
                .collect();
            assert_eq!(versions, [release]);
            assert_eq!(case.names(), [folder, "node"]);
        }
    }
}

/// npm is Node's own program on npm's own script, told to run no package script and to install
/// in the new folder alone, with the install home in the place of the owner's folders, a cache
/// in it, and the app's own two files as its configuration.
#[test]
fn npm_is_told_nothing_of_the_owners() {
    let case = case();
    let setup = case.layout.setup();
    let npm = npm(&case.setup).expect("npm");
    assert_eq!(npm.program, case.setup.join("node/node.exe"));
    assert_eq!(npm.args, [case.setup.join("node").join(SCRIPT)]);
    plan(&case, &claude_files("1.0.1"), 0, "");
    let ran = install_cli(&setup, &npm, TARGET, &cli(CLAUDE, Verb::Install)).expect("npm ran");
    let prefix = case.setup.join(STAGING).join("out");
    for kept_out in [&prefix, &setup.home, &setup.user_config] {
        assert!(ran.env.contains(&kept_out.clone().into()), "{kept_out:?}");
    }
    let told = told(&case);
    assert_eq!(
        told["args"],
        json!(["install", "-g", IGNORE_SCRIPTS, CLAUDE])
    );
    let env = told["env"].as_object().expect("the environment");
    let text = |path: PathBuf| Value::from(path.to_str().expect("text"));
    for name in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
        assert_eq!(env[name], text(setup.home.clone()), "{name}");
    }
    let given: Vec<(&str, Value)> = env
        .iter()
        .filter(|(name, _)| name.starts_with("npm_config"))
        .map(|(name, value)| (name.as_str(), value.clone()))
        .collect();
    let mut wanted = vec![
        ("npm_config_bin_links", "false".into()),
        ("npm_config_cache", text(setup.home.join("npm-cache"))),
        ("npm_config_globalconfig", text(setup.global_config.clone())),
        ("npm_config_ignore_scripts", "true".into()),
        ("npm_config_prefix", text(prefix)),
        ("npm_config_userconfig", text(setup.user_config.clone())),
    ];
    let mut given = given;
    given.sort_by_key(|(name, _)| *name);
    wanted.sort_by_key(|(name, _)| *name);
    assert_eq!(given, wanted);
    assert!(!env.contains_key("CARGO_MANIFEST_DIR"));
    for config in [&setup.user_config, &setup.global_config] {
        assert_eq!(fs::read(config).expect("the config"), b"");
    }
}

/// An npm run that fails answers what it said, and an update of what is not
/// installed is refused before npm runs; both leave what was there.
#[test]
fn a_failed_run_keeps_the_old_tool() {
    for (package, folder, program, files) in TOOLS {
        let case = case();
        assert_eq!(
            run(&case, package, Verb::Update),
            Err("installer_not_installed_here")
        );
        assert!(!case.layout.setup().home.join("told.json").exists());
        plan(&case, &files("1.0.1"), 0, "");
        assert_eq!(run(&case, package, Verb::Install), done());
        plan(&case, &files("1.0.2"), 7, "no network");
        let failed = run(&case, package, Verb::Update);
        assert_eq!(failed, Ok((1, "no network".to_owned())));
        assert_eq!(found(&case, program).as_deref(), Some("1.0.1"));
        assert_eq!(case.names(), [folder, "node"]);
    }
}

/// A package without its native program, of another release, with a program of no size one can
/// have, or with a manifest that is none, does not take the place of the old tool.
#[test]
fn a_package_that_fails_a_check_keeps_the_old_tool() {
    let claude = format!("node_modules/{CLAUDE}/node_modules/{CLAUDE}-win32-x64");
    for (package, files, program, platform, native_at) in [
        (
            CLAUDE,
            claude_files as Files,
            "claude.exe",
            claude.clone(),
            format!("{claude}/claude.exe"),
        ),
        (
            CODEX,
            codex_files,
            "codex.exe",
            codex_top(),
            format!("{}/vendor/{TARGET}/bin/codex.exe", codex_top()),
        ),
    ] {
        let case = case();
        plan(&case, &files("1.0.1"), 0, "");
        assert_eq!(run(&case, package, Verb::Install), done());
        let manifest = format!("{platform}/package.json");
        let other = files("1.0.3")[&manifest].clone();
        for (at, made, code) in [
            (&native_at, None, "install_native_missing"),
            (&native_at, Some("small".into()), "install_native_size"),
            (&manifest, None, "install_native_missing"),
            (&manifest, Some(other), "install_native_mismatch"),
            (&manifest, Some("{".into()), "install_native_manifest"),
            (&manifest, Some("{}".into()), "install_native_manifest"),
        ] {
            let mut changed = files("1.0.2");
            let held = changed.as_object_mut().expect("the files");
            held.remove(at);
            held.extend(made.map(|made: Value| (at.clone(), made)));
            plan(&case, &changed, 0, "");
            assert_eq!(run(&case, package, Verb::Update), Err(code), "{package}");
            assert_eq!(found(&case, program).as_deref(), Some("1.0.1"));
        }
    }
}

/// A link in the place of a native program or of its manifest is not taken for it, whatever it
/// leads to, and the old tool stays.
#[cfg(unix)]
#[test]
fn a_link_in_the_place_of_the_program_is_refused() {
    for (package, _, program, files) in TOOLS {
        let platform = match package {
            CLAUDE => format!("node_modules/{CLAUDE}/node_modules/{CLAUDE}-win32-x64"),
            _ => codex_top(),
        };
        let native_at = match package {
            CLAUDE => format!("{platform}/claude.exe"),
            _ => format!("{platform}/vendor/{TARGET}/bin/codex.exe"),
        };
        let case = case();
        plan(&case, &files("1.0.1"), 0, "");
        assert_eq!(run(&case, package, Verb::Install), done());
        for at in [native_at, format!("{platform}/package.json")] {
            let mut linked = files("1.0.2");
            let real = linked[&at].take();
            linked[format!("{at}.real")] = real;
            let name = at.rsplit('/').next().expect("a name");
            linked[&at] = json!({ "aims": format!("{name}.real") });
            plan(&case, &linked, 0, "");
            let refused = run(&case, package, Verb::Update);
            assert!(refused.is_err(), "{at}: {refused:?}");
            assert_eq!(found(&case, program).as_deref(), Some("1.0.1"));
        }
    }
}

/// An install that ended between its two renames left the old tool beside its place: it is
/// found there, and the next install puts a new one in its place and clears the rest.
#[test]
fn a_tool_set_aside_by_an_ended_install_is_found_and_replaced() {
    for (package, folder, program, files) in TOOLS {
        let case = case();
        plan(&case, &files("1.0.1"), 0, "");
        assert_eq!(run(&case, package, Verb::Install), done());
        fs::rename(
            case.setup.join(folder),
            case.setup.join(format!("{folder}.old")),
        )
        .expect("set aside");
        fs::create_dir_all(case.setup.join(STAGING).join("out/half")).expect("a leftover");
        assert_eq!(found(&case, program).as_deref(), Some("1.0.1"));
        plan(&case, &files("1.0.2"), 0, "");
        assert_eq!(run(&case, package, Verb::Update), done());
        assert_eq!(found(&case, program).as_deref(), Some("1.0.2"));
        assert_eq!(case.names(), [folder, "node"]);
    }
}

/// Without the app's own Node, or with one that lacks its program or npm's script, no npm is
/// started, also when this computer has another.
#[test]
fn npm_needs_the_apps_own_node() {
    for lacking in ["", NODE, SCRIPT] {
        let case = case();
        let at = case.setup.join("node").join(lacking);
        if lacking.is_empty() {
            fs::remove_dir_all(at).expect("gone");
        } else {
            fs::remove_file(at).expect("gone");
        }
        assert_eq!(
            run(&case, CLAUDE, Verb::Install),
            Err("install_node_missing"),
            "{lacking}"
        );
    }
}

/// Only the two command line tools on a Windows target are installed here.
#[test]
fn another_package_or_target_is_refused() {
    let case = case();
    let (setup, npm) = (case.layout.setup(), npm(&case.setup).expect("npm"));
    let asked = |package, target| {
        install_cli(&setup, &npm, target, &cli(package, Verb::Install)).map(|ran| ran.code)
    };
    assert_eq!(asked("left-pad", TARGET), Err("installer_unpinned"));
    for target in ["aarch64-apple-darwin", "unsupported"] {
        assert_eq!(asked(CLAUDE, target), Err("install_native_platform"));
        assert_eq!(asked(CODEX, target), Err("install_native_platform"));
    }
    let arm = cli_folders(&case.setup, "aarch64-pc-windows-msvc");
    let codex = "codex/node_modules/@openai/codex/node_modules/@openai/codex-win32-arm64/vendor/aarch64-pc-windows-msvc/bin";
    assert_eq!(arm[1], case.setup.join(codex));
}

const TARBALL: &str = "sha512-of-the-tarball";

fn leaked(text: String) -> &'static str {
    Box::leak(text.into_boxed_str())
}

/// A pin of context-mode of a release and what npm lays for it.
fn script_release(release: &str) -> (NpmPin, Value) {
    let text = format!("console.log('{release}')");
    let hash = STANDARD.encode(Sha512::digest(text.as_bytes()));
    let pin = NpmPin {
        version: leaked(release.to_owned()),
        integrity: TARBALL,
        program_integrity: leaked(format!("sha512-{hash}")),
        ..installers::CONTEXT_MODE
    };
    let top = "node_modules/context-mode";
    let record =
        json!({ "packages": { top: { "version": release, "integrity": TARBALL } } }).to_string();
    let files = json!({
        format!("{top}/package.json"):
            json!({ "name": "context-mode", "version": release }).to_string(),
        "node_modules/.package-lock.json": record,
        format!("{top}/{}", pin.program): text,
    });
    (pin, files)
}

/// context-mode arrives checked in its own folder and is kept once, a new pin takes the place
/// of the old one only when it passes its checks, and it is removed whole.
#[test]
fn context_mode_is_replaced_only_by_its_checked_pin() {
    let case = case();
    let setup = case.layout.setup();
    let npm = npm(&case.setup).expect("npm");
    let install = |pin: &NpmPin| {
        install_whole(&setup, &npm, pin, &npm_env(&setup))
            .map(|ran| (ran.code, String::from_utf8(ran.output).expect("text")))
    };
    let at = |pin: &NpmPin| {
        let program = "node_modules/context-mode/cli.bundle.mjs";
        let home = format!("npm/context-mode@{}", pin.version);
        Some(case.setup.join(home).join(program))
    };
    let (one, files) = script_release("1.0.1");
    plan(&case, &files, 0, "");
    assert_eq!(install(&one), done());
    assert_eq!(context_mode::installed(&setup, &one), at(&one));
    let args = told(&case)["args"].clone();
    let args: Vec<&str> = args
        .as_array()
        .expect("arguments")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(args.contains(&IGNORE_SCRIPTS) && args.contains(&"context-mode@1.0.1"));
    plan(&case, &json!({}), 7, "not asked");
    assert_eq!(install(&one), done());

    let (two, files) = script_release("1.0.2");
    plan(&case, &files, 7, "no network");
    assert_eq!(install(&two), Ok((1, "no network".to_owned())));
    plan(&case, &files, 0, "");
    for (pin, code) in [
        (
            NpmPin {
                integrity: "sha512-other",
                ..two
            },
            "install_tarball_mismatch",
        ),
        (
            NpmPin {
                program_integrity: "sha512-other",
                ..two
            },
            "install_program_mismatch",
        ),
    ] {
        assert_eq!(install(&pin), Err(code));
        assert_eq!(context_mode::installed(&setup, &one), at(&one));
    }
    assert_eq!(install(&two), done());
    assert_eq!(context_mode::installed(&setup, &two), at(&two));
    assert_eq!(context_mode::installed(&setup, &one), None);
    assert_eq!(case.names(), ["node", "npm"]);
    windows::remove(&case.setup, SHELF).expect("removed");
    assert_eq!(context_mode::installed(&setup, &two), None);
    assert_eq!(case.names(), ["node"]);
}

/// The installed program is found by its own path with its release, and while it runs its update is refused as in use, before npm is asked, with
/// the old one kept and found; once it ended the update goes through.
#[cfg(windows)]
#[test]
fn a_running_program_is_not_replaced() {
    use crate::sdk_install::programs::HostPrograms;
    use sdk::generated::programs::Provide;
    use std::process::Stdio;
    let command = kernel_processes::install::curl_path().with_file_name("cmd.exe");
    for (package, folder, program, files) in TOOLS {
        let case = case();
        let mut running = files("1.0.1");
        let native_at = match package {
            CLAUDE => format!("node_modules/{CLAUDE}/node_modules/{CLAUDE}-win32-x64/claude.exe"),
            _ => format!("{}/vendor/{TARGET}/bin/codex.exe", codex_top()),
        };
        running[&native_at] = json!({ "copy": command });
        plan(&case, &running, 0, "");
        assert_eq!(run(&case, package, Verb::Install), done());
        let at = cli_folders(&case.setup, TARGET)
            .into_iter()
            .map(|folder| folder.join(program))
            .find(|at| at.is_file())
            .expect("the program");
        let name = program.trim_end_matches(".exe").to_owned();
        let listed = HostPrograms::new(case.layout.clone()).find("test", name);
        let own = listed
            .expect("asked")
            .into_iter()
            .next()
            .expect("it is found");
        assert!(Path::new(&own.path).ends_with(program), "{}", own.path);
        assert!(
            Path::new(&own.path).starts_with(&case.setup),
            "{}",
            own.path
        );
        assert_eq!(own.version.as_deref(), Some("1.0.1"));
        let mut child = Command::new(&at)
            .arg("/q")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("it runs");
        fs::remove_file(case.layout.setup().home.join("told.json")).expect("told");
        plan(&case, &files("1.0.2"), 0, "");
        assert_eq!(run(&case, package, Verb::Update), Err("install_in_use"));
        assert!(!case.layout.setup().home.join("told.json").exists());
        assert!(at.is_file(), "the running program stays");
        assert_eq!(
            windows::remove(&case.setup, folder),
            Err("install_in_use"),
            "{package}"
        );
        assert_eq!(case.names(), [folder, "node"]);
        drop(child.stdin.take());
        child.wait().expect("it ended");
        assert_eq!(run(&case, package, Verb::Update), done());
        assert_eq!(found(&case, program).as_deref(), Some("1.0.2"));
    }
}

/// The pinned Node and then the three tools are downloaded for real through the app's own way,
/// and each is found as a program or script of its own with its release, never as a command file.
/// Node and the two programs tell that release when they start, and context-mode's script finds
/// every module it needs. Every tool is tried and printed whatever became of the ones before, and
/// all that went wrong is told at the end.
#[cfg(windows)]
#[test]
#[ignore = "downloads Node, Claude Code, Codex and context-mode from their vendors"]
fn the_real_npm_tools_download_and_start() {
    use crate::sdk_install::programs::HostPrograms;
    use installers::Installer;
    use sdk::generated::programs::Provide;
    let case = Case::new();
    let setup = case.layout.setup();
    let host = HostPrograms::new(case.layout.clone());
    let own = |name: &str| {
        let found = host.find("test", name.into()).unwrap_or_default();
        found
            .into_iter()
            .find(|one| Path::new(&one.path).starts_with(&case.setup))
    };
    let mut wrong: Vec<String> = Vec::new();
    for (installer, name, file) in [
        (Installer::Node, "node", "node.exe"),
        (Installer::ClaudeCode, "claude", "claude.exe"),
        (Installer::Codex, "codex", "codex.exe"),
        (Installer::ContextMode, "context-mode", ".mjs"),
    ] {
        let target = crate::sdk_install::HOST_TARGET;
        let recipe = installers::recipe(installer, Verb::Install, target).expect("a recipe");
        match crate::sdk_install::pinned::pinned(&recipe) {
            Ok(ran) if ran.code == 0 => {}
            Ok(ran) => {
                let said = String::from_utf8_lossy(&ran.output).into_owned();
                wrong.push(format!(
                    "{name}: its install ended with {}: {said}",
                    ran.code
                ));
            }
            Err(code) => wrong.push(format!("{name}: its install was refused: {code}")),
        }
        let Some(found) = own(name) else {
            println!("{name}: not found");
            wrong.push(format!("{name}: not found in the app's own folders"));
            continue;
        };
        let size = fs::metadata(&found.path).map(|about| about.len());
        let script = name == "context-mode";
        let program = if script {
            case.setup.join("node").join(NODE)
        } else {
            PathBuf::from(&found.path)
        };
        let script_path = script.then(|| found.path.clone());
        let args: Vec<OsString> = script_path
            .into_iter()
            .chain(["--version".to_owned()])
            .map(OsString::from)
            .collect();
        let limit = std::time::Duration::from_secs(60);
        let env = npm_env(&setup);
        let told =
            kernel_processes::run::run_tails(&program, &args, &env, &setup.home, limit, 64 * 1024);
        println!("{name}: {}", found.path);
        println!("{name}: {size:?} bytes, the app shows {:?}", found.version);
        if !found.path.ends_with(file) {
            wrong.push(format!("{name}: {} is no {file}", found.path));
        }
        if found.version.is_none() {
            wrong.push(format!("{name}: the app shows no version"));
        }
        let told = match told {
            Ok(told) => told,
            Err(error) => {
                println!("{name}: does not start: {error:?}");
                wrong.push(format!("{name}: does not start: {error:?}"));
                continue;
            }
        };
        let said = String::from_utf8_lossy(&told.stdout).trim().to_owned();
        let error = String::from_utf8_lossy(&told.stderr).trim().to_owned();
        println!(
            "{name}: answers {said:?} and {error:?}, well: {}",
            told.success
        );
        if script {
            let lacks = ["ERR_MODULE_NOT_FOUND", "Cannot find"];
            if lacks.iter().any(|lack| error.contains(lack)) {
                wrong.push(format!("{name}: lacks a module: {error}"));
            }
            continue;
        }
        let shown = found.version.unwrap_or_default();
        if !told.success || shown.is_empty() || !said.contains(&shown) {
            wrong.push(format!(
                "{name}: shown as {shown:?}, answers {said:?} {error:?}"
            ));
        }
    }
    if case.setup.join("claude-code/lib").exists() {
        wrong.push("claude: npm laid a folder of another system".to_owned());
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
