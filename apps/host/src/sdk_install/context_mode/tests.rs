use super::{install, installed};
use crate::layout::{HostLayout, LayoutScope, SetupFolders};
use crate::sdk_install::native::HOST_TARGET;
use crate::sdk_install::pinned::run_on;
use crate::sdk_install::programs::HostPrograms;
use base64::Engine as _;
use installers::NpmPin;
use kernel_processes::install::{InstallRecipe as Recipe, Verb};
use sdk::generated::programs::Provide as _;
use sha2::{Digest as _, Sha512};
use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

/// An npm that asks the registry for a tarball, refuses one that is not what the registry
/// says it is, unpacks it and records its hash, as the real one does.
const NPM: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$HOME/argv"
env > "$HOME/env"
if [ -f "$HOME/fail" ]; then echo "npm could not reach its registry" >&2; exit 1; fi
while [ $# -gt 1 ]; do
  if [ "$1" = --prefix ]; then into=$2; fi
  shift
done
name=${1%@*}
version=${1##*@}
from=$(cat "$HOME/registry")/$name-$version
curl -fsS "$from.integrity" -o "$HOME/integrity" || exit 1
curl -fsS "$from.tgz" -o "$HOME/tarball" || exit 1
found=sha512-$(openssl dgst -sha512 -binary "$HOME/tarball" | base64 | tr -d '\n')
if [ "$found" != "$(cat "$HOME/integrity")" ]; then echo EINTEGRITY >&2; exit 1; fi
mkdir -p "$into/node_modules/$name"
tar -xzf "$HOME/tarball" -C "$into/node_modules/$name" --strip-components 1 || exit 1
printf '{"packages":{"node_modules/%s":{"version":"%s","integrity":"%s"}}}' \
  "$name" "$version" "$found" > "$into/node_modules/.package-lock.json"
"#;

const PROGRAM: &[u8] = b"console.log('context-mode')\n";

fn hash(bytes: &[u8]) -> &'static str {
    let digest = base64::engine::general_purpose::STANDARD.encode(Sha512::digest(bytes));
    format!("sha512-{digest}").leak()
}

/// A package registry on this computer's own address, ended when dropped.
struct Registry {
    address: SocketAddr,
    ending: Arc<AtomicBool>,
    serving: Option<JoinHandle<()>>,
}

impl Registry {
    fn serve(files: HashMap<String, Vec<u8>>) -> Registry {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
        let address = listener.local_addr().expect("its address");
        let ending = Arc::new(AtomicBool::new(false));
        let ends = Arc::clone(&ending);
        let serving = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if ends.load(Ordering::SeqCst) {
                    return;
                }
                let mut stream = stream.expect("a request");
                let mut lines = BufReader::new(stream.try_clone().expect("a reader")).lines();
                let first = lines.next().expect("a line").expect("readable");
                for line in lines {
                    if line.expect("readable").is_empty() {
                        break;
                    }
                }
                let asked = first.split(' ').nth(1).expect("a path");
                let none = Vec::new();
                let (state, body) = match files.get(asked.trim_start_matches('/')) {
                    Some(body) => ("200 OK", body),
                    None => ("404 Not Found", &none),
                };
                let head = format!(
                    "HTTP/1.1 {state}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).expect("a head");
                stream.write_all(body).expect("a body");
            }
        });
        Registry {
            address,
            ending,
            serving: Some(serving),
        }
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        self.ending.store(true, Ordering::SeqCst);
        drop(TcpStream::connect(self.address));
        if let Some(serving) = self.serving.take() {
            serving.join().expect("the registry ends");
        }
    }
}

struct Case {
    dir: tempfile::TempDir,
    layout: HostLayout,
    registry: Option<Registry>,
    _scope: LayoutScope,
}

impl Case {
    fn new() -> Case {
        let dir = tempfile::tempdir().expect("a temp folder");
        let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
        let (home, data) = (base.join("home"), base.join("data"));
        for folder in [&home, &data] {
            fs::create_dir_all(folder).expect("a fixture folder");
        }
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
        let setup = layout.setup();
        setup.prepare().expect("the setup folders");
        let bin = setup.node.join("bin");
        fs::create_dir_all(&bin).expect("the node folder");
        fs::write(bin.join("npm"), NPM).expect("the fake npm");
        fs::set_permissions(bin.join("npm"), fs::Permissions::from_mode(0o755)).expect("runs");
        Case {
            dir,
            layout,
            registry: None,
            _scope: scope,
        }
    }

    fn setup(&self) -> SetupFolders {
        self.layout.setup()
    }

    /// Serves one version of the package and answers the pin that names it.
    fn publish(&mut self, version: &str, program: &[u8]) -> NpmPin {
        let made = self.dir.path().join(format!("made-{version}"));
        let package = made.join("package");
        fs::create_dir_all(&package).expect("a package folder");
        let manifest = format!(r#"{{"name":"context-mode","version":"{version}"}}"#);
        fs::write(package.join("package.json"), manifest).expect("a manifest");
        fs::write(package.join("cli.bundle.mjs"), program).expect("a program");
        self.pack(&made, version, program)
    }

    fn pack(&mut self, made: &Path, version: &str, program: &[u8]) -> NpmPin {
        let tarball = made.join("made.tgz");
        let packed = Command::new("/usr/bin/tar")
            .arg("-czf")
            .arg(&tarball)
            .args(["-C", made.to_str().expect("a UTF-8 path"), "package"])
            .status()
            .expect("tar runs");
        assert!(packed.success());
        let tarball = fs::read(tarball).expect("the tarball");
        let integrity = hash(&tarball);
        let name = format!("context-mode-{version}");
        let registry = Registry::serve(HashMap::from([
            (format!("{name}.tgz"), tarball),
            (format!("{name}.integrity"), integrity.into()),
        ]));
        fs::write(
            self.setup().home.join("registry"),
            format!("http://{}", registry.address),
        )
        .expect("the registry's address");
        self.registry = Some(registry);
        NpmPin {
            version: version.to_owned().leak(),
            integrity,
            program_integrity: hash(program),
            ..installers::CONTEXT_MODE
        }
    }

    fn install(&self, pin: &NpmPin) -> Result<(u32, String), &'static str> {
        let npm = super::super::pinned::pinned_npm(&self.setup()).expect("npm");
        let env = super::super::pinned::base_env(&self.setup());
        install(&self.setup(), &npm, pin, &env)
            .map(|ran| (ran.code, String::from_utf8_lossy(&ran.output).into_owned()))
    }

    fn kept(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(self.setup().setup.join("npm")) else {
            return Vec::new();
        };
        entries
            .map(|one| one.expect("an entry").file_name())
            .map(|name| name.into_string().expect("a UTF-8 name"))
            .collect()
    }

    fn program(&self, version: &str) -> PathBuf {
        self.setup().setup.join(format!(
            "npm/context-mode@{version}/node_modules/context-mode/cli.bundle.mjs"
        ))
    }

    fn ran(&self) -> bool {
        fs::remove_file(self.setup().home.join("argv")).is_ok()
    }
}

const DONE: Result<(u32, String), &str> = Ok((0, String::new()));

fn done(found: Result<(u32, String), &'static str>) {
    assert_eq!(found.map(|(code, _)| (code, String::new())), DONE);
}

#[test]
fn a_program_file_with_another_hash_is_not_installed() {
    let mut case = Case::new();
    let pin = case.publish("1.0.169", PROGRAM);
    let other = NpmPin {
        program_integrity: hash(b"another program"),
        ..pin
    };
    assert_eq!(case.install(&other), Err("install_program_mismatch"));
    assert!(case.ran());
    assert_eq!(case.kept(), Vec::<String>::new());
    assert_eq!(installed(&case.setup(), &other), None);
}

#[test]
fn a_tarball_with_another_hash_is_not_installed() {
    let mut case = Case::new();
    let pin = case.publish("1.0.169", PROGRAM);
    let other = NpmPin {
        integrity: hash(b"another tarball"),
        ..pin
    };
    assert_eq!(case.install(&other), Err("install_tarball_mismatch"));
    assert_eq!(case.kept(), Vec::<String>::new());
}

#[test]
fn the_pinned_release_is_fetched_without_scripts_and_kept_once() {
    let mut case = Case::new();
    let pin = case.publish("1.0.169", PROGRAM);
    done(case.install(&pin));
    let argv = fs::read_to_string(case.setup().home.join("argv")).expect("npm ran");
    let argv: Vec<&str> = argv.lines().collect();
    assert_eq!(argv[..2], ["install", "--prefix"]);
    assert_eq!(
        argv[3..],
        [
            "--ignore-scripts",
            "--no-save",
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            "--loglevel=error",
            "context-mode@1.0.169",
        ]
    );
    let env = fs::read_to_string(case.setup().home.join("env")).expect("npm ran");
    let home = format!("HOME={}", case.setup().home.display());
    for line in ["npm_config_ignore_scripts=true", home.as_str()] {
        assert!(env.lines().any(|one| one == line), "{line}");
    }
    assert_eq!(case.kept(), ["context-mode@1.0.169"]);
    let program = case.program("1.0.169");
    assert_eq!(installed(&case.setup(), &pin), Some(program.clone()));

    assert!(case.ran());
    done(case.install(&pin));
    assert!(!case.ran(), "an install that is there runs nothing");

    fs::write(&program, "changed later").expect("a changed program");
    assert_eq!(installed(&case.setup(), &pin), None);
    done(case.install(&pin));
    assert_eq!(fs::read(&program).expect("the program"), PROGRAM);
}

#[test]
fn a_new_release_replaces_the_old_one_only_once_it_is_checked() {
    let mut case = Case::new();
    let old = case.publish("1.0.168", b"the older program");
    done(case.install(&old));
    let new = case.publish("1.0.169", PROGRAM);

    fs::write(case.setup().home.join("fail"), "").expect("a marker");
    let failed = case.install(&new);
    let said = "npm could not reach its registry\n".to_owned();
    assert_eq!(failed, Ok((1, said)));
    assert_eq!(case.kept(), ["context-mode@1.0.168"]);
    assert!(installed(&case.setup(), &old).is_some());

    let left = case.setup().setup.join("npm/.context-mode-left-by-a-crash");
    fs::create_dir(&left).expect("a left folder");
    fs::remove_file(case.setup().home.join("fail")).expect("npm works again");
    done(case.install(&new));
    assert_eq!(case.kept(), ["context-mode@1.0.169"]);
}

#[test]
fn a_link_in_place_of_the_program_is_not_the_program() {
    let mut case = Case::new();
    let outside = case.dir.path().join("outside.mjs");
    fs::write(&outside, PROGRAM).expect("a file outside");
    let made = case.dir.path().join("made");
    fs::create_dir_all(made.join("package")).expect("a package folder");
    let manifest = r#"{"name":"context-mode","version":"1.0.169"}"#;
    fs::write(made.join("package/package.json"), manifest).expect("a manifest");
    symlink(&outside, made.join("package/cli.bundle.mjs")).expect("a link");
    let pin = case.pack(&made, "1.0.169", PROGRAM);
    assert_eq!(case.install(&pin), Err("install_program_mismatch"));
    assert_eq!(case.kept(), Vec::<String>::new());
}

#[test]
fn the_app_installs_only_its_own_pin_and_lists_only_that() {
    let mut case = Case::new();
    case.publish("1.0.169", PROGRAM);
    let recipe = installers::recipe(
        installers::Installer::ContextMode,
        Verb::Install,
        HOST_TARGET,
    )
    .expect("a pinned tool");
    let run =
        |recipe: &Recipe| run_on(&case.layout, HOST_TARGET, false, recipe).map(|ran| ran.code);
    assert_eq!(run(&recipe), Err("install_tarball_mismatch"));
    let other = Recipe::NpmGlobal {
        package: "context-mode".to_owned(),
        version: "1.0.170".to_owned(),
        verb: Verb::Install,
        flags: vec!["--ignore-scripts".to_owned()],
    };
    assert_eq!(run(&other), Err("installer_unpinned"));

    let host = HostPrograms::new(case.layout.clone());
    let id = || "context-mode".to_owned();
    assert_eq!(host.find("installers", id()), Ok(Vec::new()));
    let pin = host.pin("installers", id()).expect("a listed name");
    assert_eq!(pin.map(|pin| pin.version).as_deref(), Some("1.0.169"));

    fs::remove_dir_all(case.setup().node).expect("no Node");
    assert_eq!(run(&recipe), Err("install_node_missing"));
}

#[test]
fn a_removed_context_mode_is_found_no_more_and_installs_again() {
    let mut case = Case::new();
    let pin = case.publish("1.0.0", b"one");
    assert_eq!(case.install(&pin).map(|ran| ran.0), Ok(0));
    let removed = crate::sdk_install::pinned::remove_on(&case.layout, "context-mode");
    assert_eq!(removed.map(|ran| ran.code), Ok(0));
    assert!(installed(&case.setup(), &pin).is_none() && case.kept().is_empty());
    assert!(case.setup().node.join("bin/npm").exists());
    assert_eq!(case.install(&pin).map(|ran| ran.0), Ok(0));
    assert!(installed(&case.setup(), &pin).is_some());
}
