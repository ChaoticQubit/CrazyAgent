/// A second install waits for the setup lock longer than the programs of any one holder may run.
#[test]
fn the_wait_for_the_lock_outlasts_every_holder() {
    use std::time::Duration;
    let holders = [
        super::super::archive::LONGEST,
        super::NPM_LIMIT,
        #[cfg(unix)]
        super::super::uv_tool::LONGEST,
        #[cfg(windows)]
        super::super::windows::TOOL_LONGEST,
    ];
    for holder in holders {
        assert!(
            super::LOCK_WAIT > holder + Duration::from_secs(60),
            "{holder:?}"
        );
    }
}

#[cfg(unix)]
mod rows {
    use crate::layout::{HostLayout, LayoutScope, SetupFolders};
    use crate::sdk_install::pinned::{PrefixLock, host_translated, pinned, run_on};
    use crate::sdk_install::{InstallCaps, native};
    use kernel_processes::install::{InstallRecipe as Recipe, SystemManager, Verb};
    use sdk::process::{InstallRecipe, InstallVerb, Installer, Provide};
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::fs;
    use std::io::{Read, Write};
    use std::os::unix::fs::{PermissionsExt, symlink};
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    const CLAUDE: &str = "@anthropic-ai/claude-code";
    const CODEX: &str = "@openai/codex";
    const PLACEHOLDER: &[u8] = b"placeholder";
    const NOISE: [&str; 4] = ["PWD", "SHLVL", "_", "OLDPWD"];

    struct Case {
        dir: tempfile::TempDir,
        layout: HostLayout,
        _scope: LayoutScope,
    }

    impl Case {
        fn new() -> Case {
            let dir = tempfile::tempdir().expect("a temp folder");
            let base = kernel_sandbox::paths::canonical(dir.path()).expect("the temp folder");
            let home = base.join("home");
            let data = base.join("data");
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
            Case {
                dir,
                layout,
                _scope: scope,
            }
        }

        fn setup(&self) -> SetupFolders {
            self.layout.setup()
        }

        fn root(&self) -> PathBuf {
            self.layout.state_root().to_path_buf()
        }

        fn scratch(&self) -> PathBuf {
            self.dir.path().to_path_buf()
        }

        fn node_stub(&self, script: &str) {
            let setup = self.setup();
            setup.prepare().expect("the setup folders");
            let bin = setup.node.join("bin");
            fs::create_dir_all(&bin).expect("the node bin folder");
            let npm = bin.join("npm");
            fs::write(&npm, script).expect("the stub npm");
            fs::set_permissions(&npm, fs::Permissions::from_mode(0o755)).expect("executable");
        }

        fn recorded(&self, name: &str) -> Option<String> {
            fs::read_to_string(self.setup().home.join(name)).ok()
        }

        fn runs(&self) -> usize {
            self.recorded("runs").map_or(0, |text| text.lines().count())
        }

        fn argv(&self) -> Vec<String> {
            self.recorded("argv")
                .expect("the stub ran")
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn env(&self) -> BTreeMap<String, String> {
            self.recorded("env")
                .expect("the stub ran")
                .lines()
                .filter_map(|line| line.split_once('='))
                .filter(|(name, _)| !NOISE.contains(name))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect()
        }

        fn wrapper(&self) -> PathBuf {
            wrapper_in(&self.root())
        }

        fn installed(&self, package: &str) {
            self.setup().prepare().expect("the setup folders");
            fs::create_dir_all(self.setup().prefix.join("lib/node_modules").join(package))
                .expect("an installed package");
        }

        fn lay_claude(&self, key: &str) {
            self.setup().prepare().expect("the setup folders");
            lay_tree(&self.root(), key, PLACEHOLDER, &binary());
        }

        fn placed(&self) -> Vec<u8> {
            fs::read(self.wrapper().join("bin/claude.exe")).expect("bin/claude.exe")
        }
    }

    fn wrapper_in(root: &Path) -> PathBuf {
        root.join("setup/harnesses/lib/node_modules/@anthropic-ai/claude-code")
    }

    fn binary() -> Vec<u8> {
        (0..9000u32).map(|n| (n % 251) as u8).collect()
    }

    fn lay_tree(root: &Path, key: &str, placeholder: &[u8], bytes: &[u8]) {
        let wrapper = wrapper_in(root);
        let platform = wrapper.join(format!("node_modules/@anthropic-ai/claude-code-{key}"));
        fs::create_dir_all(wrapper.join("bin")).expect("bin");
        fs::create_dir_all(&platform).expect("platform");
        fs::write(wrapper.join("bin/claude.exe"), placeholder).expect("placeholder");
        fs::write(
            wrapper.join("package.json"),
            format!(
                r#"{{"name":"{CLAUDE}","version":"2.1.309","bin":{{"claude":"bin/claude.exe"}},"optionalDependencies":{{"{CLAUDE}-{key}":"2.1.309"}}}}"#
            ),
        )
        .expect("wrapper manifest");
        fs::write(
            platform.join("package.json"),
            format!(r#"{{"name":"{CLAUDE}-{key}","version":"2.1.309"}}"#),
        )
        .expect("platform manifest");
        fs::write(platform.join("claude"), bytes).expect("platform binary");
    }

    fn host_key() -> &'static str {
        native::row(native::HOST_TARGET, false)
            .expect("the host is in the key table")
            .key
    }

    fn stub(key: Option<&str>, exit: u8, pause: Option<(&Path, &Path)>) -> String {
        let mut text = String::from(
            "#!/bin/sh\nprintf 'x\\n' >> \"$HOME/runs\"\n: > \"$HOME/argv\"\nfor a in \"$@\"; do printf '%s\\n' \"$a\" >> \"$HOME/argv\"; done\nenv > \"$HOME/env\"\n",
        );
        if let Some((ready, go)) = pause {
            text.push_str(&format!(
                "echo up > '{}'\nread token < '{}'\n",
                ready.display(),
                go.display()
            ));
        }
        if let Some(key) = key {
            let wrapper = "\"$npm_config_prefix/lib/node_modules/@anthropic-ai/claude-code\"";
            let platform = format!("{wrapper}/node_modules/@anthropic-ai/claude-code-{key}");
            text.push_str(&format!(
                "mkdir -p {wrapper}/bin {platform}\nprintf '%s' 'placeholder' > {wrapper}/bin/claude.exe\nprintf '%s' '{{\"name\":\"{CLAUDE}\",\"version\":\"2.1.309\",\"bin\":{{\"claude\":\"bin/claude.exe\"}},\"optionalDependencies\":{{\"{CLAUDE}-{key}\":\"2.1.309\"}}}}' > {wrapper}/package.json\nprintf '%s' '{{\"name\":\"{CLAUDE}-{key}\",\"version\":\"2.1.309\"}}' > {platform}/package.json\nhead -c 9000 /dev/zero > {platform}/claude\n"
            ));
        }
        text.push_str(&format!("exit {exit}\n"));
        text
    }

    fn cli(package: &str, verb: Verb) -> Recipe {
        Recipe::NpmGlobal {
            package: package.to_owned(),
            version: String::new(),
            verb,
            flags: vec!["--ignore-scripts".to_owned()],
        }
    }

    fn sdk_cli(package: &str, verb: InstallVerb) -> InstallRecipe {
        InstallRecipe {
            installer: Installer::NpmGlobal,
            name: package.to_owned(),
            verb: Some(verb),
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

    fn zeros() -> Vec<u8> {
        vec![0u8; 9000]
    }

    #[test]
    fn rn1_each_cli_installs_and_updates_through_host_with_scripts_off_once() {
        let cases = [
            (CLAUDE, InstallVerb::Install),
            (CLAUDE, InstallVerb::Update),
            (CODEX, InstallVerb::Install),
            (CODEX, InstallVerb::Update),
        ];
        assert_eq!(cases.len(), 4);
        for (package, verb) in cases {
            let case = Case::new();
            let key = (package == CLAUDE).then(host_key);
            case.node_stub(&stub(key, 0, None));
            if verb == InstallVerb::Update {
                case.installed(package);
            }
            let ran = InstallCaps::HOST
                .install("installers", sdk_cli(package, verb))
                .unwrap_or_else(|refusal| panic!("{package} {verb:?}: {refusal:?}"));
            assert_eq!(ran.code, 0, "{package} {verb:?}");
            let argv = case.argv();
            assert_eq!(
                argv,
                ["install", "-g", "--ignore-scripts", package],
                "{package} {verb:?}"
            );
            assert_eq!(
                argv.iter().filter(|arg| *arg == "--ignore-scripts").count(),
                1
            );
            assert_eq!(case.runs(), 1);
        }
    }

    #[test]
    fn rn2_the_child_env_is_exactly_the_fixed_base_list() {
        assert!(
            std::env::vars_os().any(|(name, _)| {
                let name = name.to_string_lossy();
                name.starts_with("CARGO") || name.starts_with("NEXTEST")
            }),
            "the test process must carry variables that a leak would show"
        );
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        pinned(&cli(CODEX, Verb::Install)).expect("the install runs");
        let setup = case.setup();
        let text = |path: &Path| path.to_string_lossy().into_owned();
        let want: BTreeMap<String, String> = [
            ("HOME", text(&setup.home)),
            (
                "PATH",
                format!("{}:/usr/bin:/bin", text(&setup.node.join("bin"))),
            ),
            ("npm_config_ignore_scripts", "true".to_owned()),
            ("npm_config_userconfig", text(&setup.user_config)),
            ("npm_config_globalconfig", text(&setup.global_config)),
            ("npm_config_prefix", text(&setup.prefix)),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
        assert_eq!(case.env(), want);
        for config in [&setup.user_config, &setup.global_config] {
            assert_eq!(fs::metadata(config).expect("a config file").len(), 0);
        }
    }

    #[test]
    fn rn3_a_recipe_outside_the_pins_is_unpinned_and_spawns_nothing() {
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        let recipes = [
            cli("left-pad", Verb::Install),
            Recipe::NpmGlobal {
                package: CODEX.to_owned(),
                version: "0.1.0".to_owned(),
                verb: Verb::Install,
                flags: vec!["--ignore-scripts".to_owned()],
            },
            Recipe::SelfUpdate {
                program: "claude".to_owned(),
                args: vec!["update".to_owned()],
            },
            Recipe::BrewCask {
                name: "codex".to_owned(),
                verb: Verb::Install,
            },
            Recipe::BrewFormula {
                name: "codex".to_owned(),
                verb: Verb::Install,
            },
            Recipe::UvTool {
                package: "aider".to_owned(),
                version: "1.0.0".to_owned(),
                python: "3.12".to_owned(),
                lock: "x".to_owned(),
            },
            Recipe::Winget {
                id: "OpenAI.Codex".to_owned(),
                version: "1.0.0".to_owned(),
            },
            Recipe::SystemPackage {
                manager: SystemManager::AptGet,
                package: "nodejs".to_owned(),
            },
        ];
        for recipe in &recipes {
            assert_eq!(
                pinned(recipe).map(|_| ()),
                Err("installer_unpinned"),
                "{recipe:?}"
            );
        }
        assert_eq!(case.runs(), 0);
    }

    #[test]
    fn rn4_an_update_of_a_package_not_in_the_prefix_is_refused() {
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        for package in [CLAUDE, CODEX] {
            assert_eq!(
                pinned(&cli(package, Verb::Update)).map(|_| ()),
                Err("installer_not_installed_here"),
                "{package}"
            );
        }
        assert_eq!(case.runs(), 0);
        case.installed(CODEX);
        assert_eq!(
            pinned(&cli(CLAUDE, Verb::Update)).map(|_| ()),
            Err("installer_not_installed_here")
        );
        assert!(pinned(&cli(CODEX, Verb::Update)).is_ok());
        assert_eq!(case.runs(), 1);
    }

    #[test]
    fn rn5_no_pinned_node_is_node_missing() {
        let case = Case::new();
        assert_eq!(
            pinned(&cli(CODEX, Verb::Install)).map(|_| ()),
            Err("install_node_missing")
        );
        assert!(!case.setup().node.exists());
    }

    #[test]
    fn rn5_an_npm_that_resolves_outside_the_node_folder_is_node_missing() {
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        let outside = case.scratch().join("outside-npm");
        fs::write(&outside, stub(None, 0, None)).expect("an outside program");
        fs::set_permissions(&outside, fs::Permissions::from_mode(0o755)).expect("executable");
        let npm = case.setup().node.join("bin/npm");
        fs::remove_file(&npm).expect("the stub");
        symlink(&outside, &npm).expect("a link out");
        assert_eq!(
            pinned(&cli(CODEX, Verb::Install)).map(|_| ()),
            Err("install_node_missing")
        );
        assert_eq!(case.runs(), 0);
    }

    #[test]
    fn rn5_no_recorded_layout_is_layout_unrecorded() {
        assert_eq!(
            pinned(&cli(CODEX, Verb::Install)).map(|_| ()),
            Err("install_layout_unrecorded")
        );
    }

    #[test]
    fn a_linked_setup_folder_is_refused() {
        let case = Case::new();
        let outside = case.scratch().join("outside");
        fs::create_dir(&outside).expect("an outside folder");
        symlink(&outside, case.setup().setup).expect("a link as the setup folder");
        assert_eq!(
            pinned(&cli(CODEX, Verb::Install)).map(|_| ()),
            Err("install_setup_unsafe")
        );
        assert_eq!(fs::read_dir(&outside).expect("outside").count(), 0);
    }

    #[test]
    fn rn23_an_install_and_an_update_of_claude_code_place_the_binary_after_exit_zero() {
        for verb in [InstallVerb::Install, InstallVerb::Update] {
            let case = Case::new();
            case.node_stub(&stub(Some(host_key()), 0, None));
            if verb == InstallVerb::Update {
                case.lay_claude(host_key());
            }
            let ran = InstallCaps::HOST
                .install("installers", sdk_cli(CLAUDE, verb))
                .expect("the run");
            assert_eq!(ran.code, 0);
            assert_eq!(case.placed(), zeros(), "{verb:?}");
            let mode = fs::metadata(case.wrapper().join("bin/claude.exe"))
                .expect("placed")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o755);
            let names: Vec<_> = fs::read_dir(case.wrapper().join("bin"))
                .expect("bin")
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            assert_eq!(names, vec![OsString::from("claude.exe")]);
        }
    }

    #[test]
    fn rn23_a_nonzero_npm_exit_places_nothing_and_returns_its_code() {
        let case = Case::new();
        case.node_stub(&stub(Some(host_key()), 1, None));
        let ran = InstallCaps::HOST
            .install("installers", sdk_cli(CLAUDE, InstallVerb::Install))
            .expect("the run");
        assert_eq!(ran.code, 1);
        assert_eq!(case.placed(), PLACEHOLDER);
    }

    /// What a failed npm says names neither the setup folder, also where a link leads to it, nor
    /// the owner's home.
    #[test]
    fn a_failed_run_names_no_folder_of_the_owner() {
        let case = Case::new();
        let setup = case.setup().setup;
        let home = std::env::var("HOME").expect("the owner's home");
        let named = format!("echo 'no {}/uv, no {home}/a.txt'", setup.display());
        case.node_stub(&format!("#!/bin/sh\n{named}\nexit 1\n"));
        let ran = InstallCaps::HOST
            .install("installers", sdk_cli(CODEX, InstallVerb::Install))
            .expect("the run");
        let said = String::from_utf8(ran.output).expect("text");
        assert_eq!(said.trim_end(), "no [REDACTED]/uv, no [REDACTED]/a.txt");
    }

    #[test]
    fn rn23_codex_never_places() {
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        case.lay_claude(host_key());
        let ran = InstallCaps::HOST
            .install("installers", sdk_cli(CODEX, InstallVerb::Install))
            .expect("the run");
        assert_eq!(ran.code, 0);
        assert_eq!(case.placed(), PLACEHOLDER);
    }

    #[test]
    fn rn23_a_placement_refusal_is_the_executors_code() {
        let case = Case::new();
        case.node_stub(&stub(Some("darwin-x64"), 0, None));
        let recipe = cli(CLAUDE, Verb::Install);
        assert_eq!(
            run_on(&case.layout, "x86_64-apple-darwin", true, &recipe).map(|_| ()),
            Err("install_native_translated")
        );
        assert_eq!(case.placed(), PLACEHOLDER);
        let bare = Case::new();
        bare.node_stub(&stub(None, 0, None));
        assert_eq!(
            pinned(&recipe).map(|_| ()),
            Err("install_native_missing"),
            "an npm run that left no wrapper"
        );
    }

    #[test]
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    fn rn23_the_rosetta_read_answers_false_on_a_native_arm64_host() {
        assert!(!host_translated("x86_64-apple-darwin"));
        assert!(!host_translated("aarch64-apple-darwin"));
    }

    #[test]
    fn rn23_the_rosetta_read_is_only_consulted_for_the_intel_mac() {
        for target in [
            "aarch64-apple-darwin",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
        ] {
            assert!(!host_translated(target), "{target}");
        }
    }

    #[test]
    fn the_prefix_lock_has_one_holder_at_a_time() {
        let case = Case::new();
        case.setup().prepare().expect("the setup folders");
        let path = case.setup().prefix_lock;
        let held = PrefixLock::take(&path).expect("the first holder");
        assert!(PrefixLock::try_take(&path).expect("a probe").is_none());
        drop(held);
        let again = PrefixLock::try_take(&path).expect("a probe");
        assert!(again.is_some());
    }

    #[test]
    fn the_executor_holds_the_prefix_lock_while_npm_runs() {
        let case = Case::new();
        let (ready, go) = (case.scratch().join("ready"), case.scratch().join("go"));
        for fifo in [&ready, &go] {
            mkfifo(fifo);
        }
        case.node_stub(&stub(None, 0, Some((&ready, &go))));
        let layout = case.layout.clone();
        let runner = std::thread::spawn(move || {
            let _scope = LayoutScope::enter(&layout);
            pinned(&cli(CODEX, Verb::Install)).map(|ran| ran.code)
        });
        within("npm signals ready", move || {
            let mut said = String::new();
            fs::File::open(&ready)
                .expect("the ready fifo")
                .read_to_string(&mut said)
                .expect("npm is running");
        });
        let lock = case.setup().prefix_lock;
        assert!(
            PrefixLock::try_take(&lock).expect("a probe").is_none(),
            "the prefix lock is free while npm runs"
        );
        within("npm takes the release", move || {
            let mut release = fs::OpenOptions::new()
                .write(true)
                .open(&go)
                .expect("the go fifo");
            release.write_all(b"go\n").expect("release npm");
        });
        assert_eq!(runner.join().expect("the runner"), Ok(0));
        assert!(PrefixLock::try_take(&lock).expect("a probe").is_some());
    }

    fn within<T: Send + 'static>(what: &str, work: impl FnOnce() -> T + Send + 'static) -> T {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || sender.send(work()));
        receiver
            .recv_timeout(Duration::from_secs(30))
            .unwrap_or_else(|_| panic!("{what}: no result before the deadline"))
    }

    fn mkfifo(path: &Path) {
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .expect("mkfifo runs");
        assert!(made.success());
    }

    #[test]
    fn a_held_prefix_lock_is_refused_when_the_wait_ends() {
        let case = Case::new();
        case.setup().prepare().expect("the setup folders");
        let path = case.setup().prefix_lock;
        let held = PrefixLock::take(&path).expect("the first holder");
        let waiting = path.clone();
        let refused = within("the bounded wait", move || {
            PrefixLock::take_within(&waiting, Duration::from_millis(30)).map(|_| ())
        });
        assert_eq!(refused, Err("install_lock_failed"));
        drop(held);
        assert!(PrefixLock::take_within(&path, Duration::ZERO).is_ok());
    }

    #[test]
    fn a_linked_pinned_node_folder_is_refused_and_runs_nothing() {
        let case = Case::new();
        case.node_stub(&stub(None, 0, None));
        let node = case.setup().node;
        let elsewhere = case.root().join("setup/other-node");
        fs::rename(&node, &elsewhere).expect("moved aside");
        symlink(&elsewhere, &node).expect("a linked node folder");
        assert_eq!(
            pinned(&cli(CODEX, Verb::Install)).map(|_| ()),
            Err("install_node_missing")
        );
        assert_eq!(case.runs(), 0);
    }

    #[test]
    fn a_hard_linked_npm_config_is_refused_and_keeps_the_other_files_bytes() {
        let case = Case::new();
        case.setup().prepare().expect("the setup folders");
        let victim = case.root().join("victim");
        fs::write(&victim, b"keep me").expect("the victim");
        fs::remove_file(case.setup().user_config).expect("the config");
        fs::hard_link(&victim, case.setup().user_config).expect("a hard link");
        assert_eq!(case.setup().prepare(), Err("install_setup_unsafe"));
        assert_eq!(fs::read(&victim).expect("the victim"), b"keep me");
    }

    #[test]
    fn a_fifo_in_place_of_an_npm_config_is_refused_without_waiting() {
        let case = Case::new();
        case.setup().prepare().expect("the setup folders");
        let config = case.setup().user_config;
        fs::remove_file(&config).expect("the config");
        mkfifo(&config);
        let setup = case.setup();
        let refused = within("prepare over a fifo", move || setup.prepare());
        assert_eq!(refused, Err("install_setup_unsafe"));
    }

    struct Prefix {
        dir: tempfile::TempDir,
    }

    impl Prefix {
        fn new(bytes: &[u8]) -> Prefix {
            let dir = tempfile::tempdir().expect("a temp folder");
            let root = dir.path().join("state");
            lay_tree(&root, "darwin-arm64", PLACEHOLDER, bytes);
            Prefix { dir }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("state")
        }

        fn bin(&self) -> PathBuf {
            wrapper_in(&self.root()).join("bin")
        }

        fn place(&self) -> Result<(), &'static str> {
            native::place(&self.root(), "aarch64-apple-darwin", false)
        }

        fn names(&self) -> Vec<OsString> {
            let mut names: Vec<_> = fs::read_dir(self.bin())
                .expect("bin")
                .map(|entry| entry.expect("entry").file_name())
                .collect();
            names.sort();
            names
        }
    }

    #[test]
    fn concurrent_places_on_one_prefix_share_no_staging_name() {
        let bytes: Vec<u8> = (0..(8u32 << 20)).map(|n| (n % 251) as u8).collect();
        let prefix = std::sync::Arc::new(Prefix::new(&bytes));
        let start = std::sync::Arc::new(std::sync::Barrier::new(8));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let (prefix, start) = (prefix.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    (0..3).map(|_| prefix.place()).collect::<Vec<_>>()
                })
            })
            .collect();
        for thread in threads {
            for outcome in thread.join().expect("a placer") {
                assert_eq!(outcome, Ok(()));
            }
        }
        assert_eq!(
            fs::read(prefix.bin().join("claude.exe")).expect("placed"),
            bytes
        );
        assert_eq!(prefix.names(), vec![OsString::from("claude.exe")]);
    }

    #[test]
    fn a_staging_file_of_a_dead_process_is_swept() {
        let prefix = Prefix::new(&binary());
        let mut child = std::process::Command::new("/usr/bin/true")
            .spawn()
            .expect("a child");
        let dead = child.id();
        child.wait().expect("the child ended");
        let stale = prefix.bin().join(format!("{}.{dead}.7", native::STAGING));
        fs::write(&stale, b"stale").expect("a stale staging file");
        prefix.place().expect("place");
        assert!(!stale.exists());
        assert_eq!(prefix.names(), vec![OsString::from("claude.exe")]);
    }

    #[test]
    fn a_staging_file_of_a_live_call_survives_a_place() {
        let prefix = Prefix::new(&binary());
        let live = prefix.bin().join(format!(
            "{}.{}.4000000000",
            native::STAGING,
            std::process::id()
        ));
        fs::write(&live, b"in flight").expect("a live staging file");
        prefix.place().expect("place");
        assert_eq!(fs::read(&live).expect("kept"), b"in flight");
    }
}

#[cfg(windows)]
mod windows {
    use crate::layout::{HostLayout, LayoutScope};
    use crate::sdk_install::HOST_TARGET;
    use crate::sdk_install::pinned::{PrefixLock, pinned, removed};
    use kernel_processes::install::{InstallRecipe as Recipe, Verb};
    use std::ffi::OsString;

    fn layout(base: &std::path::Path) -> HostLayout {
        let base = kernel_sandbox::paths::canonical(base).expect("the temp folder");
        let env = move |name: &str| -> Option<OsString> {
            (name == "LOCALAPPDATA").then(|| base.clone().into_os_string())
        };
        HostLayout::from_env(&env).expect("the fixture layout")
    }

    /// A package, a Python tool or a download that is not the pin's is not installed on Windows, and
    /// nothing but a tool of a pin is removed. Nothing is made for any of them.
    #[test]
    fn what_has_no_pin_on_windows_is_refused() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let layout = layout(dir.path());
        let _scope = LayoutScope::enter(&layout);
        for (package, version) in [
            ("left-pad", ""),
            ("@openai/codex", "0.0.1"),
            ("context-mode", "0.0.1"),
        ] {
            let recipe = Recipe::NpmGlobal {
                package: package.to_owned(),
                version: version.to_owned(),
                verb: Verb::Install,
                flags: vec!["--ignore-scripts".to_owned()],
            };
            assert_eq!(pinned(&recipe).map(|_| ()), Err("installer_unpinned"));
        }
        let other = Recipe::PowershellArchive {
            version: installers::POWERSHELL_VERSION.to_owned(),
            target: HOST_TARGET.to_owned(),
            sha256: "0".repeat(64),
        };
        assert_eq!(pinned(&other).map(|_| ()), Err("installer_unpinned"));
        for pin in &installers::TOOL_PINS {
            let older = Recipe::UvTool {
                package: pin.package.to_owned(),
                version: "0.0.1".to_owned(),
                python: pin.python.to_owned(),
                lock: pin.lock.to_owned(),
            };
            assert_eq!(pinned(&older).map(|_| ()), Err("installer_unpinned"));
        }
        for package in ["left-pad", "@openai/codex", "graphify"] {
            let asked = removed(package).map(|_| ());
            assert_eq!(asked, Err("installer_unavailable"), "{package}");
        }
        assert!(!layout.setup().setup.exists());
    }

    /// The three npm tools need the app's own Node first, whichever this computer has.
    #[test]
    fn the_npm_tools_ask_for_the_apps_own_node_on_windows() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let layout = layout(dir.path());
        let _scope = LayoutScope::enter(&layout);
        layout.prepare().expect("the host folders");
        for installer in [
            installers::Installer::ClaudeCode,
            installers::Installer::Codex,
            installers::Installer::ContextMode,
        ] {
            let recipe = installers::recipe(installer, Verb::Install, HOST_TARGET);
            let asked = pinned(&recipe.expect("a recipe")).map(|_| ());
            assert_eq!(asked, Err("install_node_missing"), "{installer:?}");
        }
    }

    /// The Python tools need the app's own uv first, whichever this computer has, and removing one
    /// that is not there is done.
    #[test]
    fn the_python_tools_ask_for_the_apps_own_uv_on_windows() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let layout = layout(dir.path());
        let _scope = LayoutScope::enter(&layout);
        layout.prepare().expect("the host folders");
        for pin in &installers::TOOL_PINS {
            let tool = installers::installer(pin.id).expect("a tool");
            let recipe = installers::recipe(tool, Verb::Install, HOST_TARGET).expect("a recipe");
            let asked = pinned(&recipe).map(|_| ());
            assert_eq!(asked, Err("install_uv_missing"), "{}", pin.id);
            assert_eq!(removed(pin.package).map(|ran| ran.code), Ok(0));
        }
    }

    /// PowerShell is removed under the setup lock, which one holder has at a time, and removing
    /// it when it is not there is done too.
    #[test]
    fn powershell_is_removed_under_the_lock_on_windows() {
        let dir = tempfile::tempdir().expect("a temp folder");
        let layout = layout(dir.path());
        let _scope = LayoutScope::enter(&layout);
        layout.prepare().expect("the host folders");
        assert_eq!(removed("powershell").map(|ran| ran.code), Ok(0));
        let setup = layout.setup();
        let held = PrefixLock::take(&setup.prefix_lock).expect("the lock");
        let second = PrefixLock::try_take(&setup.prefix_lock).expect("asked");
        assert!(second.is_none());
        drop(held);
        let own = setup.setup.join("powershell");
        std::fs::create_dir(&own).expect("a folder");
        std::fs::write(own.join("pwsh.exe"), b"one").expect("a file");
        assert_eq!(removed("powershell").map(|ran| ran.code), Ok(0));
        assert!(!own.exists());
    }
}

#[cfg(unix)]
#[test]
fn the_prefix_lock_file_is_private_and_keeps_its_bytes() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("lock");
    drop(super::PrefixLock::take(&path).expect("a new lock file"));
    let mode = std::fs::metadata(&path).expect("made").permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    std::fs::write(&path, b"kept").expect("bytes");
    drop(super::PrefixLock::take(&path).expect("again"));
    assert_eq!(std::fs::read(&path).expect("read"), b"kept");
}

#[cfg(unix)]
#[test]
fn a_prefix_lock_file_that_is_not_the_owners_own_is_refused() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().expect("tempdir");
    let at = |name: &str| dir.path().join(name);
    let made = |name: &str, mode: u32| {
        std::fs::write(at(name), b"").expect("a file");
        std::fs::set_permissions(at(name), std::fs::Permissions::from_mode(mode)).expect("mode");
        at(name)
    };
    let shared = made("shared", 0o640);
    let others = made("others", 0o601);
    let twice = made("twice", 0o600);
    std::fs::hard_link(&twice, at("second")).expect("a second name");
    let target = made("target", 0o600);
    symlink(&target, at("linked")).expect("a link");
    std::fs::create_dir(at("folder")).expect("a folder");
    let pipe = std::process::Command::new("/usr/bin/mkfifo")
        .args(["-m", "600"])
        .arg(at("pipe"))
        .status()
        .expect("mkfifo");
    assert!(pipe.success());
    for path in [
        shared,
        others,
        twice,
        at("linked"),
        at("folder"),
        at("pipe"),
    ] {
        let got = super::PrefixLock::try_take(&path).map(|lock| lock.is_some());
        assert_eq!(got, Err("install_lock_failed"), "{}", path.display());
    }
}
