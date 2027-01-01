use std::cell::RefCell;

use super::*;
use crate::sdk_install::windows::tests::Case;

const TARGET: &str = "x86_64-pc-windows-msvc";
const GRAPHIFY: ToolPin = TOOL_PINS[0];
const HEADROOM: ToolPin = TOOL_PINS[1];

/// A stand-in for uv: it has the newest release of each Python version to download, makes the
/// environment or puts the program in it that a step asks for, and keeps what it was told.
struct Uv {
    pythons: PathBuf,
    newest: RefCell<Vec<(&'static str, &'static str)>>,
    told: RefCell<Vec<Vec<String>>>,
    env: RefCell<Vec<(String, OsString)>>,
    spoils: fn(&Path),
    fails: Option<&'static str>,
}

impl Uv {
    fn of(case: &Case) -> Uv {
        Uv {
            pythons: case.setup.join(PYTHONS),
            newest: RefCell::new(vec![("3.12", "3.12.15"), ("3.13", "3.13.9")]),
            told: RefCell::new(Vec::new()),
            env: RefCell::new(Vec::new()),
            spoils: |_| {},
            fails: None,
        }
    }

    fn run(&self, step: &Step, env: &[(&str, OsString)]) -> Result<InstallResult, &'static str> {
        let args: Vec<String> = step
            .args
            .iter()
            .map(|arg| arg.to_str().expect("text").to_owned())
            .collect();
        let after = |name: &str| {
            let at = args.iter().position(|arg| arg == name).expect(name);
            args[at + 1].clone()
        };
        let kind = args[0].clone();
        if kind == "venv" {
            self.environment(
                &after("--python"),
                Path::new(args.last().expect("a folder")),
            );
        } else {
            let python = PathBuf::from(after("--python"));
            let scripts = python.parent().expect("a folder");
            let lock = fs::read_to_string(after("--requirements")).expect("the lock");
            let pin = TOOL_PINS
                .iter()
                .find(|pin| lock.contains(&format!("{}==", pin.package)));
            let id = pin.expect("a pinned lock").id;
            fs::write(scripts.join(format!("{id}.exe")), b"starts python.exe").expect("a program");
            (self.spoils)(scripts.parent().expect("an environment"));
        }
        *self.env.borrow_mut() = env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), value.clone()))
            .collect();
        self.told.borrow_mut().push(args);
        let failed = self.fails == Some(kind.as_str());
        Ok(InstallResult {
            code: u32::from(failed),
            output: Vec::new(),
            stderr: if failed {
                b"no network".to_vec()
            } else {
                Vec::new()
            },
        })
    }

    /// Makes an environment as uv does: a version without a release takes the newest one that is
    /// there, or downloads one, and names it by a link; a release is named by its own folder.
    fn environment(&self, asked: &str, venv: &Path) {
        let exact = asked.matches('.').count() == 2;
        let newest = self.newest.borrow();
        let known = newest.iter().find(|(version, _)| *version == asked);
        let release = if exact {
            asked
        } else {
            known.expect("a version").1
        };
        let folder = self.pythons.join(python_name(release));
        if !folder.is_dir() {
            fs::create_dir_all(&folder).expect("a Python");
            fs::write(folder.join(PYTHON), release).expect("its program");
            fs::create_dir_all(self.pythons.join(".temp")).expect("uv's own folder");
            fs::write(self.pythons.join(".lock"), b"").expect("uv's own file");
        }
        let mut named = folder.clone();
        if !exact {
            named = self.pythons.join(python_name(asked));
            if fs::symlink_metadata(&named).is_err() {
                link(&named, &folder);
            }
        }
        fs::create_dir_all(venv.join(SCRIPTS)).expect("an environment");
        fs::write(venv.join(SCRIPTS).join(PYTHON), b"starts the Python").expect("its Python");
        let settings = format!("home = {}\nrelocatable = true\n", named.display());
        fs::write(venv.join(SETTINGS), settings).expect("its settings");
    }
}

fn python_name(release: &str) -> String {
    format!("{}{release}{}", PYTHON_NAME.0, PYTHON_NAME.1)
}

fn link(at: &Path, to: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, at).expect("a link");
    #[cfg(windows)]
    {
        let command = kernel_processes::install::curl_path().with_file_name("cmd.exe");
        let made = std::process::Command::new(command)
            .args(["/d", "/c", "mklink", "/J"])
            .args([at, to])
            .output()
            .expect("mklink runs");
        assert!(made.status.success(), "{made:?}");
    }
}

fn case() -> Case {
    let case = Case::new();
    lay_uv(&case);
    case
}

fn lay_uv(case: &Case) {
    fs::create_dir_all(case.setup.join(UV_FOLDER)).expect("uv's folder");
    fs::write(case.setup.join(UV_FOLDER).join(UV), b"uv").expect("uv");
}

fn recipe(pin: &ToolPin) -> Recipe {
    Recipe::UvTool {
        package: pin.package.to_owned(),
        version: pin.version.to_owned(),
        python: pin.python.to_owned(),
        lock: pin.lock.to_owned(),
    }
}

fn install(case: &Case, pin: &ToolPin, uv: &Uv) -> Result<(u32, String), &'static str> {
    let run = |step: &Step, env: &[(&str, OsString)]| uv.run(step, env);
    install_tool(&case.layout.setup(), pin, &recipe(pin), run)
        .map(|ran| (ran.code, String::from_utf8(ran.output).expect("text")))
}

fn done() -> Result<(u32, String), &'static str> {
    Ok((0, "installed".to_owned()))
}

/// The release of the Python a found tool runs on and the version the app shows for it, when its
/// program is where agents find it.
fn found(case: &Case, id: &str) -> Option<(String, String)> {
    let folder = tool_folder(&case.setup, id)?;
    let program = folder.join(format!("{id}.exe"));
    assert!(program.is_file(), "{}", program.display());
    let named = python_folder(&folder.with_file_name(SETTINGS)).expect("its Python");
    let release = fs::read_to_string(named.join(PYTHON)).expect("it is there");
    let version = crate::sdk_install::windows::written_version(&program)?;
    Some((release, version))
}

fn shown(release: &str, pin: &ToolPin) -> Option<(String, String)> {
    Some((release.to_owned(), pin.version.to_owned()))
}

/// The folders and links among the Pythons.
fn pythons(case: &Case) -> Vec<String> {
    let entries = fs::read_dir(case.setup.join(PYTHONS)).expect("the Pythons");
    let mut names: Vec<String> = entries
        .map(|entry| entry.expect("an entry"))
        .filter(|entry| !entry.file_type().expect("its kind").is_file())
        .map(|entry| entry.file_name().into_string().expect("text"))
        .collect();
    names.sort();
    names
}

/// Each tool arrives whole in a folder of its own, its program and version are found there, and
/// it names the folder of an exact release; uv's link and its own folder are gone. Installed
/// again from the same lock, uv is not asked.
#[test]
fn each_tool_arrives_whole_on_an_exact_python() {
    let case = case();
    let uv = Uv::of(&case);
    for pin in &TOOL_PINS {
        assert_eq!(found(&case, pin.id), None);
        assert_eq!(install(&case, pin, &uv), done());
        assert_eq!(found(&case, pin.id), shown("3.12.15", pin));
        assert_eq!(pythons(&case), [python_name("3.12.15")]);
        uv.told.borrow_mut().clear();
        assert_eq!(install(&case, pin, &uv), done());
        assert!(uv.told.borrow().is_empty());
    }
    assert!(!case.setup.join(STAGING).exists());
}

/// uv is told the pin's Python, then exactly the release it took, and to install the lock's wheels
/// by hash only. Its whole environment is the app's own.
#[test]
fn uv_is_told_only_what_the_app_says() {
    let case = case();
    let uv = Uv::of(&case);
    assert_eq!(install(&case, &GRAPHIFY, &uv), done());
    let setup = case.layout.setup();
    let told = uv.told.borrow();
    let python = |args: &[String]| {
        let at = args.iter().position(|arg| arg == "--python");
        args[at.expect("a Python") + 1].clone()
    };
    assert_eq!(told.len(), 3);
    assert_eq!(
        (python(&told[0]), python(&told[1])),
        ("3.12".into(), "3.12.15".into())
    );
    for venv in &told[..2] {
        for flag in ["--managed-python", "--no-config", "--no-project"] {
            assert!(venv.iter().any(|arg| arg == flag), "{flag}: {venv:?}");
        }
    }
    for flag in ["--require-hashes", "--no-build", "--no-config"] {
        assert!(told[2].iter().any(|arg| arg == flag), "{flag}");
    }
    let mut env = uv.env.borrow().clone();
    let mut wanted: Vec<(String, OsString)> = kernel_install::system_env()
        .into_iter()
        .chain(
            ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"]
                .map(|name| (name, setup.home.clone().into_os_string())),
        )
        .chain([
            ("UV_CACHE_DIR", setup.home.join("uv-cache").into_os_string()),
            ("UV_LINK_MODE", "copy".into()),
            ("UV_NO_CONFIG", "1".into()),
            ("UV_NO_PROGRESS", "1".into()),
            ("UV_PYTHON_ARCH", "x86_64".into()),
            ("UV_PYTHON_INSTALL_BIN", "0".into()),
            (
                "UV_PYTHON_INSTALL_DIR",
                case.setup.join("python").into_os_string(),
            ),
            ("UV_PYTHON_INSTALL_REGISTRY", "0".into()),
            ("UV_VENV_RELOCATABLE", "1".into()),
        ])
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    env.sort();
    wanted.sort();
    assert_eq!(env, wanted);
}

/// A run of uv that fails at either step tells what it said and keeps the old tool.
#[test]
fn a_failed_run_keeps_the_old_tool() {
    let newer = ToolPin {
        python: "3.13",
        ..GRAPHIFY
    };
    for step in ["venv", "pip"] {
        let case = case();
        assert_eq!(install(&case, &GRAPHIFY, &Uv::of(&case)), done());
        let uv = Uv {
            fails: Some(step),
            ..Uv::of(&case)
        };
        let told = Ok((1, "no network".to_owned()));
        assert_eq!(install(&case, &newer, &uv), told, "{step}");
        assert_eq!(found(&case, "graphify"), shown("3.12.15", &GRAPHIFY));
        assert!(!case.setup.join(STAGING).exists());
    }
}

/// What uv left is refused, and the old tool kept, when a program is missing, empty or too
/// large, names the folder it was made in, or when the Python is another than the pin's.
#[test]
fn what_is_not_whole_keeps_the_old_tool() {
    fn program(venv: &Path) -> PathBuf {
        venv.join(SCRIPTS).join("graphify.exe")
    }
    fn names(venv: &Path, home: &Path) {
        let settings = format!("home = {}\n", home.display());
        fs::write(venv.join(SETTINGS), settings).expect("its settings");
    }
    fn python_at(at: &Path) {
        fs::create_dir_all(at).expect("a Python");
        fs::write(at.join(PYTHON), b"another").expect("its program");
    }
    fn all(venv: &Path) -> PathBuf {
        venv.ancestors()
            .nth(3)
            .expect("the setup folder")
            .join(PYTHONS)
    }
    type Spoil = (&'static str, fn(&Path));
    let spoils: [Spoil; 9] = [
        ("no program", |venv| {
            fs::remove_file(program(venv)).expect("gone")
        }),
        ("no Python beside it", |venv| {
            fs::remove_file(venv.join(SCRIPTS).join(PYTHON)).expect("gone");
        }),
        ("an empty program", |venv| {
            fs::write(program(venv), b"").expect("a file")
        }),
        ("too large a program", |venv| {
            let size = usize::try_from(LAUNCHER_BYTES_MAX).expect("a size") + 1;
            fs::write(program(venv), vec![b'a'; size]).expect("a file");
        }),
        ("names its first folder", |venv| {
            let at = format!("#!{}", venv.join(SCRIPTS).join(PYTHON).display());
            fs::write(program(venv), at).expect("a file");
        }),
        ("a Python elsewhere", |venv| {
            let at = all(venv).with_file_name(python_name("3.12.15"));
            python_at(&at);
            names(venv, &at);
        }),
        ("a link to a Python", |venv| {
            names(venv, &all(venv).join(python_name("3.12")));
        }),
        ("a Python for arm64", |venv| {
            let at = all(venv).join("cpython-3.12.15-windows-aarch64-none");
            python_at(&at);
            names(venv, &at);
        }),
        ("a Python that is gone", |venv| {
            names(venv, &all(venv).join(python_name("3.12.1")));
        }),
    ];
    let newer = ToolPin {
        version: "0.9.10",
        ..GRAPHIFY
    };
    for (what, spoils) in spoils {
        let case = case();
        assert_eq!(install(&case, &GRAPHIFY, &Uv::of(&case)), done());
        let uv = Uv {
            spoils,
            ..Uv::of(&case)
        };
        assert_eq!(install(&case, &newer, &uv), Err(TOOL_MISSING), "{what}");
        assert_eq!(
            found(&case, "graphify"),
            shown("3.12.15", &GRAPHIFY),
            "{what}"
        );
        assert!(!case.setup.join(STAGING).exists(), "{what}");
    }
}

/// uv replaced whole and a newer Python leave every tool as it was: a Python goes once no tool in
/// its place or set aside names it, and the last one goes with the last tool.
#[test]
fn a_python_stays_as_long_as_a_tool_names_it() {
    let case = case();
    let uv = Uv::of(&case);
    for pin in &TOOL_PINS {
        assert_eq!(install(&case, pin, &uv), done());
    }
    fs::remove_dir_all(case.setup.join(UV_FOLDER)).expect("uv goes");
    lay_uv(&case);
    assert_eq!(found(&case, "graphify"), shown("3.12.15", &GRAPHIFY));
    let newer = |pin| ToolPin {
        python: "3.13",
        ..pin
    };
    assert_eq!(install(&case, &newer(GRAPHIFY), &uv), done());
    assert_eq!(found(&case, "graphify"), shown("3.13.9", &GRAPHIFY));
    assert_eq!(found(&case, "headroom"), shown("3.12.15", &HEADROOM));
    let both = [python_name("3.12.15"), python_name("3.13.9")];
    assert_eq!(pythons(&case), both);
    let aside = |name: &str| case.setup.join(name);
    fs::rename(aside("headroom"), aside("headroom.old")).expect("set aside");
    assert_eq!(remove_tool(&case.setup, &GRAPHIFY), Ok(()));
    assert_eq!(pythons(&case), [python_name("3.12.15")]);
    assert_eq!(found(&case, "headroom"), shown("3.12.15", &HEADROOM));
    assert_eq!(install(&case, &newer(HEADROOM), &uv), done());
    assert_eq!(pythons(&case), [python_name("3.13.9")]);
    assert_eq!(remove_tool(&case.setup, &HEADROOM), Ok(()));
    assert_eq!(pythons(&case), [""; 0]);
    assert_eq!(found(&case, "headroom"), None);
}

/// While one tool does not tell which Python it needs, none is removed.
#[test]
fn no_python_goes_while_a_tool_cannot_be_read() {
    let case = case();
    let uv = Uv::of(&case);
    for pin in &TOOL_PINS {
        assert_eq!(install(&case, pin, &uv), done());
    }
    let settings = case.setup.join("headroom").join(VENV).join(SETTINGS);
    fs::remove_file(settings).expect("gone");
    assert_eq!(remove_tool(&case.setup, &GRAPHIFY), Ok(()));
    assert_eq!(pythons(&case), [python_name("3.12.15")]);
}

/// An install that ended between its two renames left the old tool beside its place: it is found
/// there with its Python, and the next install puts a new one in its place and clears the rest. A
/// tool whose Python is gone is not found and is made anew.
#[test]
fn a_tool_set_aside_or_without_its_python_is_replaced() {
    let case = case();
    let uv = Uv::of(&case);
    assert_eq!(install(&case, &GRAPHIFY, &uv), done());
    let (place, aside) = (case.setup.join("graphify"), case.setup.join("graphify.old"));
    fs::rename(&place, &aside).expect("set aside");
    fs::create_dir_all(case.setup.join(STAGING).join("out/half")).expect("a leftover");
    assert_eq!(found(&case, "graphify"), shown("3.12.15", &GRAPHIFY));
    assert_eq!(install(&case, &GRAPHIFY, &uv), done());
    assert!(place.is_dir() && !aside.exists() && !case.setup.join(STAGING).exists());
    assert_eq!(found(&case, "graphify"), shown("3.12.15", &GRAPHIFY));
    fs::remove_dir_all(case.setup.join(PYTHONS)).expect("the Pythons go");
    assert_eq!(found(&case, "graphify"), None);
    assert_eq!(install(&case, &GRAPHIFY, &uv), done());
    assert_eq!(found(&case, "graphify"), shown("3.12.15", &GRAPHIFY));
}

/// Without the app's own uv nothing is started or made.
#[test]
fn the_tools_need_the_apps_own_uv() {
    let case = Case::new();
    let uv = Uv::of(&case);
    for folder in [false, true] {
        if folder {
            fs::create_dir_all(case.setup.join(UV_FOLDER).join(UV)).expect("no file");
        }
        assert_eq!(install(&case, &GRAPHIFY, &uv), Err(UV_MISSING));
        assert!(uv.told.borrow().is_empty());
        assert!(!case.setup.join(PYTHONS).exists());
    }
}

/// Both tools are offered on both Windows targets with the locks every system has.
#[test]
fn both_tools_are_pinned_for_windows() {
    use installers::Installer;
    use kernel_processes::install::Verb;
    for target in [TARGET, "aarch64-pc-windows-msvc"] {
        for (installer, pin) in [
            (Installer::Graphify, &GRAPHIFY),
            (Installer::Headroom, &HEADROOM),
        ] {
            let offered = installers::recipe(installer, Verb::Install, target);
            assert_eq!(offered, Ok(recipe(pin)));
        }
    }
}

/// The installed program is found by its own path with the pin's version. While it runs, an update
/// and a removal are refused as in use, before uv is asked, with the tool and its Python kept; once
/// it ended both go through.
#[cfg(windows)]
#[test]
fn a_running_program_is_not_replaced_or_removed() {
    use crate::sdk_install::programs::HostPrograms;
    use sdk::generated::programs::Provide;
    use std::process::{Command, Stdio};
    let command = kernel_install::curl_path().with_file_name("cmd.exe");
    for pin in &TOOL_PINS {
        let case = case();
        let uv = Uv::of(&case);
        assert_eq!(install(&case, pin, &uv), done());
        let program = tool_folder(&case.setup, pin.id)
            .expect("its folder")
            .join(format!("{}.exe", pin.id));
        fs::copy(&command, &program).expect("a program that runs");
        let host = HostPrograms::new(case.layout.clone());
        let listed = host.find("test", pin.id.into()).expect("asked");
        assert_eq!(listed.len(), 1);
        assert_eq!(Path::new(&listed[0].path), program);
        assert_eq!(listed[0].version.as_deref(), Some(pin.version));
        let offered = host.pin("test", pin.id.into()).expect("asked");
        assert_eq!(offered.expect("a pin").version, pin.version);
        let mut child = Command::new(&program)
            .arg("/q")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .expect("it runs");
        uv.told.borrow_mut().clear();
        let newer = ToolPin {
            python: "3.13",
            ..*pin
        };
        assert_eq!(install(&case, &newer, &uv), Err("install_in_use"));
        assert!(uv.told.borrow().is_empty());
        assert_eq!(remove_tool(&case.setup, pin), Err("install_in_use"));
        assert!(program.is_file());
        assert_eq!(pythons(&case), [python_name("3.12.15")]);
        drop(child.stdin.take());
        child.wait().expect("it ended");
        assert_eq!(install(&case, &newer, &uv), done());
        assert_eq!(found(&case, pin.id), shown("3.13.9", pin));
        assert_eq!(remove_tool(&case.setup, pin), Ok(()));
        assert_eq!(pythons(&case), [""; 0]);
    }
}

/// The longest path below a folder, in the units Windows counts, and the path.
#[cfg(windows)]
fn longest(folder: &Path) -> (usize, PathBuf) {
    use std::os::windows::ffi::OsStrExt;
    let mut longest = (0, PathBuf::new());
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            let length = path.as_os_str().encode_wide().count();
            if length > longest.0 {
                longest = (length, path.clone());
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            }
        }
    }
    longest
}

/// The pinned uv and then both tools are downloaded for real through the app's own way. Each is
/// found as a program of its own with the pin's version, tells that version when it starts, and
/// does so again after an update put a new folder in its place and uv's own folder was replaced.
/// At the end both are removed, and the Python goes with the last. Every step is tried and printed
/// whatever became of the ones before, with the longest path made under the setup folder, and all
/// that went wrong is told at the end.
#[cfg(windows)]
#[test]
#[ignore = "downloads uv, Python, graphify and headroom from their vendors"]
fn the_real_python_tools_download_start_and_are_updated() {
    use crate::sdk_install::HOST_TARGET;
    use crate::sdk_install::pinned::{pinned, removed};
    use crate::sdk_install::programs::HostPrograms;
    use installers::Installer;
    use kernel_processes::install::Verb;
    use sdk::generated::programs::Provide;
    let case = Case::new();
    let setup = case.layout.setup();
    let host = HostPrograms::new(case.layout.clone());
    let wrong: RefCell<Vec<String>> = RefCell::new(Vec::new());
    let fault = |what: String| {
        println!("WRONG {what}");
        wrong.borrow_mut().push(what);
    };
    let put = |installer: Installer, name: &str, when: &str| {
        let recipe = installers::recipe(installer, Verb::Install, HOST_TARGET).expect("a recipe");
        let started = std::time::Instant::now();
        match pinned(&recipe) {
            Ok(ran) if ran.code == 0 => {
                println!("{name}, {when}: installed in {:?}", started.elapsed());
            }
            Ok(ran) => fault(format!(
                "{name}, {when}: ended with {}: {}",
                ran.code,
                String::from_utf8_lossy(&ran.output)
            )),
            Err(code) => fault(format!("{name}, {when}: refused: {code}")),
        }
    };
    let starts = |pin: &ToolPin, when: &str| {
        let name = pin.id;
        let listed = host.find("test", name.into()).unwrap_or_default();
        let Some(one) = listed.into_iter().next() else {
            return fault(format!("{name}, {when}: not found"));
        };
        let size = fs::metadata(&one.path).map(|about| about.len());
        println!("{name}, {when}: {}, {size:?} bytes", one.path);
        println!("{name}, {when}: the app shows {:?}", one.version);
        if one.version.as_deref() != Some(pin.version) {
            fault(format!("{name}, {when}: shown as {:?}", one.version));
        }
        let limit = Duration::from_secs(5 * 60);
        let told = kernel_processes::run::run_tails(
            Path::new(&one.path),
            &["--version".into()],
            &home_env(&setup),
            &setup.home,
            limit,
            64 * 1024,
        );
        match told {
            Ok(told) => {
                let said = String::from_utf8_lossy(&told.stdout).trim().to_owned();
                let error = String::from_utf8_lossy(&told.stderr).trim().to_owned();
                println!("{name}, {when}: answers {said:?} and {error:?}");
                let tells = [&said, &error]
                    .iter()
                    .any(|text| text.contains(pin.version));
                if !told.success || !tells {
                    fault(format!("{name}, {when}: answers {said:?} and {error:?}"));
                }
            }
            Err(error) => fault(format!("{name}, {when}: does not start: {error:?}")),
        }
    };
    let measured = |when: &str| {
        let before = setup.setup.as_os_str().len();
        for part in [PYTHONS, "graphify", "headroom", "home"] {
            let (length, path) = longest(&setup.setup.join(part));
            let staged = match part {
                "graphify" | "headroom" => length + STAGING.len() + 1 + OUT.len() - part.len(),
                _ => length,
            };
            println!(
                "{when}: longest path in {part}: {length}, {staged} while it was made, {before} of it the setup folder: {}",
                path.display()
            );
        }
    };
    let tools = [
        (Installer::Graphify, &GRAPHIFY),
        (Installer::Headroom, &HEADROOM),
    ];
    put(Installer::Uv, "uv", "first");
    for (installer, pin) in tools {
        put(installer, pin.id, "first");
        starts(pin, "first");
    }
    println!(
        "Pythons: {:?}",
        fs::read_dir(setup.setup.join(PYTHONS)).map(|_| pythons(&case))
    );
    measured("first");
    put(Installer::Uv, "uv", "again");
    for (_, pin) in tools {
        starts(pin, "after uv was replaced");
    }
    for (installer, pin) in tools {
        let mark = setup.setup.join(pin.id).join("before");
        if let Err(error) = fs::write(setup.setup.join(pin.id).join(LOCK_FILE), b"an older lock")
            .and_then(|()| fs::write(&mark, b""))
        {
            fault(format!("{}: has no folder: {error}", pin.id));
        }
        put(installer, pin.id, "update");
        if mark.exists() {
            fault(format!("{}: its folder was not replaced", pin.id));
        }
        starts(pin, "after its update");
    }
    measured("after the updates");
    for (_, pin) in tools {
        match removed(pin.package) {
            Ok(_) => println!("{}: removed", pin.id),
            Err(code) => fault(format!("{}: not removed: {code}", pin.id)),
        }
        if setup.setup.join(pin.id).exists() {
            fault(format!("{}: its folder is still there", pin.id));
        }
    }
    let left = fs::read_dir(setup.setup.join(PYTHONS)).map(|_| pythons(&case));
    println!("Pythons left: {left:?}");
    if left.is_ok_and(|left| !left.is_empty()) {
        fault("a Python is left that no tool names".to_owned());
    }
    let wrong = wrong.into_inner();
    assert!(wrong.is_empty(), "{wrong:#?}");
}
