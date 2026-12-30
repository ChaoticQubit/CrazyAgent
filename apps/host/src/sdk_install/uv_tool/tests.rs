use crate::layout::{HostLayout, LayoutScope, SetupFolders};
use crate::sdk_install::native::HOST_TARGET;
use crate::sdk_install::pinned::{remove_on, run_on};
use crate::sdk_install::programs::HostPrograms;
use kernel_processes::install::{InstallRecipe as Recipe, Verb};
use sdk::generated::programs::Provide as _;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

const UV: &str = r#"#!/bin/sh
{ printf '%s\n' "$@"; echo ===; } >> "$HOME/argv"
env > "$HOME/env"
if [ -f "$HOME/fail-$1" ]; then echo "uv refused a file" >&2; exit 1; fi
if [ "$1" = venv ]; then
  for last; do :; done
  mkdir -p "$last/bin" && printf '#!/bin/sh\n' > "$last/bin/python" && chmod 755 "$last/bin/python"
fi
if [ "$1" = pip ] && [ ! -f "$HOME/no-program" ]; then
  for name in graphify headroom; do
    printf '#!/bin/sh\n' > "${5%/python}/$name" && chmod 755 "${5%/python}/$name"
  done
fi
"#;

struct Case {
    _dir: tempfile::TempDir,
    owner: PathBuf,
    layout: HostLayout,
    _scope: LayoutScope,
}

impl Case {
    fn new() -> Case {
        let dir = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
        let owner = base.join("home");
        let data = base.join("data");
        for folder in [&owner, &data] {
            fs::create_dir_all(folder).expect("a fixture folder");
        }
        let home = owner.clone();
        let env = move |name: &str| -> Option<OsString> {
            match name {
                "HOME" => Some(home.clone().into_os_string()),
                "LOCALAPPDATA" => Some(data.clone().into_os_string()),
                _ => None,
            }
        };
        let layout = HostLayout::from_env(&env).expect("the fixture layout");
        layout.prepare().expect("the fixture folders");
        let scope = LayoutScope::enter(&layout);
        let case = Case {
            _dir: dir,
            owner,
            layout,
            _scope: scope,
        };
        let setup = case.setup();
        setup.prepare().expect("the setup folders");
        fs::create_dir(&setup.uv).expect("the uv folder");
        fs::set_permissions(&setup.uv, fs::Permissions::from_mode(0o700)).expect("private");
        program(&setup.uv.join("uv"), UV);
        case
    }

    fn setup(&self) -> SetupFolders {
        self.layout.setup()
    }

    fn run(&self, recipe: &Recipe) -> Result<(u32, String), &'static str> {
        run_on(&self.layout, HOST_TARGET, false, recipe)
            .map(|ran| (ran.code, String::from_utf8_lossy(&ran.output).into_owned()))
    }

    fn mark(&self, name: &str) {
        fs::write(self.setup().home.join(name), "").expect("a marker");
    }

    fn calls(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(self.setup().home.join("argv")).unwrap_or_default();
        text.split_terminator("===\n")
            .map(|call| call.lines().map(str::to_owned).collect())
            .collect()
    }

    fn link(&self, name: &str) -> PathBuf {
        self.setup().setup.join("bin").join(name)
    }

    fn environments(&self, package: &str) -> Vec<PathBuf> {
        let home = self.setup().uv.join("tools").join(package);
        let Ok(entries) = fs::read_dir(home) else {
            return Vec::new();
        };
        entries.map(|one| one.expect("an entry").path()).collect()
    }
}

fn program(path: &Path, script: &str) {
    fs::write(path, script).expect("a stub");
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).expect("executable");
}

fn pinned_tool(tool: installers::Installer) -> Recipe {
    installers::recipe(tool, Verb::Install, HOST_TARGET).expect("a pinned tool")
}

fn graphify() -> Recipe {
    pinned_tool(installers::Installer::Graphify)
}

#[test]
fn the_pinned_lock_installs_with_the_fixed_arguments_and_environment() {
    let case = Case::new();
    assert_eq!(case.run(&graphify()), Ok((0, "installed".to_owned())));

    let setup = case.setup();
    let [environment] = case.environments("graphifyy").try_into().expect("one");
    let text = |path: PathBuf| path.to_str().expect("a UTF-8 path").to_owned();
    let venv = environment.join("venv");
    let calls = case.calls();
    let venv_call = [
        "venv",
        "--no-project",
        "--no-config",
        "--managed-python",
        "--python",
        "3.12",
        &text(venv.clone()),
    ];
    let pip_call = [
        "pip",
        "install",
        "--no-config",
        "--python",
        &text(venv.join("bin/python")),
        "--require-hashes",
        "--no-build",
        "--requirements",
        &text(environment.join("requirements.txt")),
    ];
    assert_eq!(calls, [venv_call.to_vec(), pip_call.to_vec()]);
    let Recipe::UvTool { lock, .. } = graphify() else {
        panic!("graphify is a uv tool");
    };
    assert_eq!(
        fs::read_to_string(environment.join("requirements.txt")).unwrap(),
        lock
    );

    let given: BTreeMap<String, String> = fs::read_to_string(setup.home.join("env"))
        .expect("the stub ran")
        .lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(name, _)| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let wanted: BTreeMap<String, String> = [
        ("PATH", "/usr/bin:/bin".to_owned()),
        ("HOME", text(setup.home.clone())),
        ("UV_CACHE_DIR", text(setup.uv.join("cache"))),
        ("UV_PYTHON_INSTALL_DIR", text(setup.uv.join("python"))),
        ("UV_PYTHON_BIN_DIR", text(setup.uv.join("python-bin"))),
        ("UV_NO_CONFIG", "1".to_owned()),
        ("UV_NO_PROGRESS", "1".to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| (name.to_owned(), value))
    .collect();
    assert_eq!(given, wanted);

    assert_eq!(
        fs::read_link(case.link("graphify")).unwrap(),
        venv.join("bin/graphify")
    );
    let found = HostPrograms::new(case.layout.clone())
        .find("installers", "graphify".to_owned())
        .expect("a listed name");
    let listed: Vec<PathBuf> = found.into_iter().map(|one| one.path.into()).collect();
    assert_eq!(listed, [case.link("graphify")]);
    assert_eq!(
        fs::read_dir(&case.owner)
            .unwrap()
            .filter(|one| { one.as_ref().is_ok_and(|one| one.file_name() == ".local") })
            .count(),
        0
    );
}

#[test]
fn a_recipe_that_is_not_the_pin_is_refused_before_uv_starts() {
    let Recipe::UvTool {
        package,
        version,
        python,
        lock,
    } = graphify()
    else {
        panic!("graphify is a uv tool");
    };
    let with = |package: &str, version: &str, python: &str, lock: String| Recipe::UvTool {
        package: package.to_owned(),
        version: version.to_owned(),
        python: python.to_owned(),
        lock,
    };
    let dropped = lock
        .lines()
        .enumerate()
        .filter(|(at, _)| *at != 1)
        .map(|(_, line)| format!("{line}\n"))
        .collect::<String>();
    assert_ne!(dropped, lock);
    let refused = [
        with(&package, "0.9.8", &python, lock.clone()),
        with(&package, &version, "3.13", lock.clone()),
        with(
            &package,
            &version,
            &python,
            lock.replacen("sha256:1", "sha256:2", 1),
        ),
        with(
            &package,
            &version,
            &python,
            format!("{lock}extra==1.0 --hash=sha256:00\n"),
        ),
        with(&package, &version, &python, dropped),
        with("graphify", &version, &python, lock.clone()),
    ];
    let case = Case::new();
    for recipe in refused {
        assert_eq!(case.run(&recipe), Err("installer_unpinned"), "{recipe:?}");
    }
    assert!(case.calls().is_empty());
    assert!(fs::symlink_metadata(case.link("graphify")).is_err());
}

#[test]
fn a_failed_install_leaves_the_working_one_in_place() {
    let case = Case::new();
    case.run(&graphify()).expect("the first install");
    let working = fs::read_link(case.link("graphify")).unwrap();
    let kept = case.environments("graphifyy");
    fs::write(
        working.parent().unwrap().join("../../requirements.txt"),
        "older pin",
    )
    .expect("the installed lock differs, so it installs again");

    case.mark("fail-pip");
    assert_eq!(
        case.run(&graphify()),
        Ok((1, "uv refused a file\n".to_owned()))
    );
    fs::remove_file(case.setup().home.join("fail-pip")).unwrap();
    case.mark("no-program");
    assert_eq!(case.run(&graphify()), Err("install_tool_missing"));

    assert_eq!(fs::read_link(case.link("graphify")).unwrap(), working);
    assert!(working.is_file());
    assert_eq!(case.environments("graphifyy"), kept);
}

#[test]
fn an_installed_pin_runs_nothing_and_a_newer_one_replaces_the_old_environment() {
    let case = Case::new();
    case.run(&graphify()).expect("the first install");
    let first = fs::read_link(case.link("graphify")).unwrap();
    assert_eq!(case.run(&graphify()), Ok((0, "installed".to_owned())));
    assert_eq!(case.calls().len(), 2);

    fs::write(
        first.parent().unwrap().join("../../requirements.txt"),
        "older pin",
    )
    .unwrap();
    assert_eq!(case.run(&graphify()), Ok((0, "installed".to_owned())));
    let second = fs::read_link(case.link("graphify")).unwrap();
    assert_ne!(second, first);
    assert!(second.is_file());
    assert_eq!(case.environments("graphifyy").len(), 1);
}

#[test]
fn only_the_apps_own_uv_file_is_ever_run() {
    let case = Case::new();
    let uv = case.setup().uv.join("uv");
    fs::remove_file(&uv).unwrap();
    assert_eq!(case.run(&graphify()), Err("install_uv_missing"));
    let elsewhere = case.owner.join("uv");
    program(&elsewhere, UV);
    symlink(&elsewhere, &uv).unwrap();
    assert_eq!(case.run(&graphify()), Err("install_uv_missing"));
    assert!(case.calls().is_empty());
}

#[test]
fn headroom_installs_from_its_own_lock_beside_graphify() {
    let case = Case::new();
    case.run(&graphify()).expect("graphify installs");
    let headroom = installers::installer("headroom").expect("headroom is pinned");
    assert_eq!(
        case.run(&pinned_tool(headroom)),
        Ok((0, "installed".to_owned()))
    );

    let [environment] = case.environments("headroom-ai").try_into().expect("one");
    let pin = installers::tool_pin("headroom-ai").expect("the headroom pin");
    let used = fs::read_to_string(environment.join("requirements.txt")).unwrap();
    assert_eq!(used, pin.lock);
    let program = environment.join("venv/bin/headroom");
    assert_eq!(fs::read_link(case.link("headroom")).unwrap(), program);
    assert!(case.link("graphify").is_file());
}

#[test]
fn a_new_environment_leaves_files_and_links_beside_the_old_ones() {
    let case = Case::new();
    case.run(&graphify()).expect("the first install");
    let tool_home = case.setup().uv.join("tools/graphifyy");
    let outside = case.owner.join("outside");
    fs::create_dir_all(outside.join("inner")).expect("outside");
    fs::write(tool_home.join("note"), "kept").expect("a file");
    symlink(&outside, tool_home.join("pointer")).expect("a link");
    let first = fs::read_link(case.link("graphify")).expect("a link");
    fs::write(
        first.parent().expect("bin").join("../../requirements.txt"),
        "older pin",
    )
    .expect("an older lock");
    case.run(&graphify()).expect("the second install");
    assert!(tool_home.join("note").is_file());
    assert!(tool_home.join("pointer").is_symlink());
    assert!(outside.join("inner").is_dir());
    assert!(!first.exists());
}

#[test]
fn a_tool_is_not_removed_or_installed_through_a_linked_folder() {
    let case = Case::new();
    case.run(&graphify()).expect("graphify");
    let uv = case.setup().uv;
    let elsewhere = case.owner.join("elsewhere");
    for part in ["tools", ""] {
        let inside = uv.join(part);
        let inside = inside.components().as_path();
        fs::rename(inside, &elsewhere).expect("moved");
        symlink(&elsewhere, inside).expect("a link");
        let unsafe_folder = Err("install_setup_unsafe");
        let removed = remove_on(&case.layout, "graphifyy").map(|ran| ran.code);
        assert_eq!(removed, unsafe_folder, "{part}");
        let installed = case.run(&graphify()).map(|(code, _)| code);
        assert_eq!(installed, unsafe_folder, "{part}");
        fs::remove_file(inside).expect("the link");
        fs::rename(&elsewhere, inside).expect("back");
    }
    assert_eq!(case.environments("graphifyy").len(), 1);
}

#[test]
fn a_removed_tool_is_found_no_more_and_the_others_and_uv_stay() {
    let case = Case::new();
    let headroom = pinned_tool(installers::Installer::Headroom);
    case.run(&graphify()).expect("graphify");
    case.run(&headroom).expect("headroom");
    let outside = case.owner.join("kept");
    fs::create_dir_all(&outside).expect("a folder");
    fs::write(outside.join("file"), "mine").expect("a file");
    let [environment] = case.environments("graphifyy").try_into().expect("one");
    symlink(&outside, environment.join("out")).expect("a link");
    let removed = |package: &str| remove_on(&case.layout, package).map(|ran| ran.code);
    for other in ["uv", "../uv", "node", "@openai/codex", ""] {
        assert_eq!(removed(other), Err("installer_unpinned"), "{other}");
    }
    assert_eq!(removed("graphifyy"), Ok(0));
    let found = |id: &str| {
        let programs = HostPrograms::new(case.layout.clone());
        programs
            .find("test", id.to_owned())
            .expect("a search")
            .len()
    };
    assert_eq!((found("graphify"), found("headroom")), (0, 1));
    assert!(case.environments("graphifyy").is_empty());
    assert!(!case.link("graphify").is_symlink() && case.setup().uv.join("uv").is_file());
    assert!(outside.join("file").is_file());
    assert_eq!(removed("graphifyy"), Ok(0));
    assert_eq!(case.run(&graphify()), Ok((0, "installed".to_owned())));
    assert_eq!(found("graphify"), 1);
}

#[test]
fn a_removal_names_a_package_and_nothing_else_and_is_never_run_as_an_install() {
    use crate::sdk_install::{InstallCaps, kernel_recipe};
    use sdk::process::{InstallRecipe, InstallVerb, Installer, Provide as _};
    let case = Case::new();
    case.run(&graphify()).expect("graphify");
    let recipe = |name: &str, version: Option<&str>| InstallRecipe {
        installer: Installer::UvTool,
        name: name.to_owned(),
        verb: Some(InstallVerb::Remove),
        version: version.map(str::to_owned),
        target: None,
        python: None,
        lock: None,
        sha256: None,
        manager: None,
        args: Vec::new(),
        flags: Vec::new(),
    };
    assert!(kernel_recipe(&recipe("graphifyy", None)).is_err());
    let install = |recipe| InstallCaps::HOST.install("installers", recipe);
    assert!(install(recipe("graphifyy", Some("1"))).is_err());
    assert!(install(recipe("uv", None)).is_err());
    assert_eq!(case.environments("graphifyy").len(), 1);
    let ran = install(recipe("graphifyy", None)).expect("removed");
    assert_eq!(ran.code, 0);
    assert!(case.environments("graphifyy").is_empty());
}
