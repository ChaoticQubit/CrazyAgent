use super::*;
use std::path::Path;

#[cfg(not(target_os = "linux"))]
#[path = "../../../../test_support/zip_support/mod.rs"]
mod zip_support;
#[cfg(not(target_os = "linux"))]
use zip_support::{LINK, PLAIN, zip};

fn npm(package: &str, flags: &[&str]) -> InstallRecipe {
    InstallRecipe::NpmGlobal {
        package: package.to_owned(),
        version: "1.2.3".to_owned(),
        verb: Verb::Install,
        flags: flags.iter().map(|flag| (*flag).to_owned()).collect(),
    }
}

fn uv_tool(package: &str, pinned: &str, wanted: &str, lock: usize) -> InstallRecipe {
    InstallRecipe::UvTool {
        package: package.to_owned(),
        version: pinned.to_owned(),
        python: wanted.to_owned(),
        lock: "x".repeat(lock),
    }
}

fn release(pinned: &str, triple: &str, hash: &str) -> InstallRecipe {
    InstallRecipe::UvRelease {
        version: pinned.to_owned(),
        target: triple.to_owned(),
        sha256: hash.to_owned(),
    }
}

fn update(args: &[&str]) -> InstallRecipe {
    InstallRecipe::SelfUpdate {
        program: "codex".to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
    }
}

const HASH: &str = "743f85035a1996ecb350659e01cd9faea9709829be09b1b4b03c73eaf3c9cd73";

/// A package name carrying a second argument is refused as a name, and every field that
/// starts with `-` is refused, so no field adds an option.
#[test]
fn a_recipe_with_an_extra_argument_is_refused() {
    assert_eq!(
        validate(&uv_tool(
            "graphifyy --index-url=http://x",
            "1.0",
            "3.12",
            10
        )),
        Err(NAME_INVALID)
    );
    assert_eq!(
        validate(&uv_tool("-graphifyy", "1.0", "3.12", 10)),
        Err(NAME_INVALID)
    );
    assert_eq!(
        validate(&uv_tool("graphifyy", "-1.0", "3.12", 10)),
        Err(VERSION_INVALID)
    );
    assert_eq!(
        validate(&uv_tool("graphifyy", "1.0", "-3.12", 10)),
        Err(TARGET_INVALID)
    );
    assert_eq!(validate(&npm("-codex", &[])), Err(NAME_INVALID));
    assert_eq!(
        validate(&release("-1", "aarch64-apple-darwin", HASH)),
        Err(VERSION_INVALID)
    );
    assert_eq!(validate(&release("1", "-x", HASH)), Err(TARGET_INVALID));
    let brew = InstallRecipe::BrewFormula {
        name: "-tmux".to_owned(),
        verb: Verb::Install,
    };
    assert_eq!(validate(&brew), Err(NAME_INVALID));
    let winget = InstallRecipe::Winget {
        id: "-astral-sh.uv".to_owned(),
        version: "0.9.0".to_owned(),
    };
    assert_eq!(validate(&winget), Err(NAME_INVALID));
    let system = InstallRecipe::SystemPackage {
        manager: SystemManager::AptGet,
        package: "-tmux".to_owned(),
    };
    assert_eq!(validate(&system), Err(NAME_INVALID));
    assert_eq!(validate(&update(&["-update"])), Err(TEMPLATE_MISMATCH));
}

/// A system package name that ends in anything but a lower-case letter or digit, or in
/// `.rpm`, is refused for both managers: apt-get reads a trailing `-` as a removal and dnf
/// reads a `.rpm` name as a local file. Plain names still pass.
#[test]
fn a_system_package_name_that_turns_the_verb_or_names_a_file_is_refused() {
    for manager in [SystemManager::AptGet, SystemManager::Dnf] {
        for (package, answer) in [
            ("tmux-", Err(NAME_INVALID)),
            ("tmux.", Err(NAME_INVALID)),
            ("tmux.rpm", Err(NAME_INVALID)),
            ("tmux", Ok(())),
            ("openssh-server", Ok(())),
        ] {
            let recipe = InstallRecipe::SystemPackage {
                manager,
                package: package.to_owned(),
            };
            assert_eq!(validate(&recipe), answer, "{manager:?} {package}");
        }
    }
}

/// A system package name its manager reads as more than one package name is refused: for
/// dnf a last `-` segment that starts with a digit, read as a version or release, and for
/// apt-get a `.`, read as a pattern over every package name when no package has the name.
/// The same shapes stay accepted for the other manager.
#[test]
fn a_system_package_name_a_manager_reads_as_a_version_or_pattern_is_refused() {
    use SystemManager::{AptGet, Dnf};
    for (manager, package, answer) in [
        (Dnf, "openssl-3.0.9-1.fc39", Err(NAME_INVALID)),
        (Dnf, "name-1.2", Err(NAME_INVALID)),
        (Dnf, "tmux-3", Err(NAME_INVALID)),
        (AptGet, "python3.11", Err(NAME_INVALID)),
        (AptGet, "t.ux", Err(NAME_INVALID)),
        (Dnf, "python3.11", Ok(())),
        (Dnf, "7zip", Ok(())),
        (Dnf, "openssh-server", Ok(())),
        (AptGet, "xorg-x11-fonts-75dpi", Ok(())),
        (AptGet, "tmux", Ok(())),
        (Dnf, "tmux", Ok(())),
    ] {
        let recipe = InstallRecipe::SystemPackage {
            manager,
            package: package.to_owned(),
        };
        assert_eq!(validate(&recipe), answer, "{manager:?} {package}");
    }
}

/// On Windows a download recipe is built from the curl and the tar of the system folder, and a
/// source that is no https or file address is refused.
#[cfg(windows)]
#[test]
fn a_download_recipe_is_built_on_windows() {
    let system = crazyagent_win_sandbox::system_folder().expect("the system folder");
    let (curl, tar) = (system.join("curl.exe"), system.join("tar.exe"));
    let built = |source: &str| {
        let uv = release("0.13.5", "x86_64-pc-windows-msvc", HASH);
        let paths = download_paths(Path::new(r"C:\s\stage"), source, Some("uv.exe"));
        steps(&uv, &paths).map(|built| built.into_iter().map(|step| step.program).collect())
    };
    assert_eq!(
        built("https://example.test/uv.zip"),
        Ok(vec![curl, tar.clone(), tar])
    );
    for source in ["http://example.test/uv.zip", r"C:\uv.zip", ""] {
        assert_eq!(built(source), Err(TEMPLATE_MISMATCH), "{source}");
    }
}

/// A self-update whose arguments are well-formed words but not a bundled list is refused.
#[test]
fn an_unlisted_self_update_arg_list_is_refused() {
    assert_eq!(validate(&update(&["update"])), Ok(()));
    assert_eq!(validate(&update(&["upgrade"])), Err(TEMPLATE_MISMATCH));
    assert_eq!(
        validate(&update(&["update", "now"])),
        Err(TEMPLATE_MISMATCH)
    );
}

/// A well-shaped npm flag not on the bundled list is refused as unlisted.
#[test]
fn an_unlisted_npm_flag_is_refused() {
    assert_eq!(
        validate(&npm("@openai/codex", &["--ignore-scripts"])),
        Ok(())
    );
    assert_eq!(
        validate(&npm("@openai/codex", &["--foreground-scripts"])),
        Err(FLAG_UNLISTED)
    );
    assert_eq!(
        validate(&npm("@openai/codex", &["-x"])),
        Err(TEMPLATE_MISMATCH)
    );
}

/// A name of `NAME_BYTES_MAX` bytes passes and one byte more is refused.
#[test]
fn a_name_past_its_bound_is_refused() {
    let at = "a".repeat(NAME_BYTES_MAX);
    let past = "a".repeat(NAME_BYTES_MAX + 1);
    assert_eq!(validate(&uv_tool(&at, "1.0", "3.12", 10)), Ok(()));
    assert_eq!(
        validate(&uv_tool(&past, "1.0", "3.12", 10)),
        Err(NAME_INVALID)
    );
}

/// A version of `VERSION_BYTES_MAX` bytes passes and one byte more is refused.
#[test]
fn a_version_past_its_bound_is_refused() {
    let at = "1".repeat(VERSION_BYTES_MAX);
    let past = "1".repeat(VERSION_BYTES_MAX + 1);
    assert_eq!(validate(&uv_tool("graphifyy", &at, "3.12", 10)), Ok(()));
    assert_eq!(
        validate(&uv_tool("graphifyy", &past, "3.12", 10)),
        Err(VERSION_INVALID)
    );
}

/// A lock of `LOCK_BYTES_MAX` bytes passes and one byte more is refused.
#[test]
fn a_lock_past_its_bound_is_refused() {
    assert_eq!(
        validate(&uv_tool("graphifyy", "1.0", "3.12", LOCK_BYTES_MAX)),
        Ok(())
    );
    assert_eq!(
        validate(&uv_tool("graphifyy", "1.0", "3.12", LOCK_BYTES_MAX + 1)),
        Err(LOCK_TOO_LARGE)
    );
}

/// A SHA-256 must be exactly 64 lower-case hex characters.
#[test]
fn a_hash_not_64_lower_hex_is_refused() {
    let triple = "aarch64-apple-darwin";
    assert_eq!(validate(&release("1", triple, HASH)), Ok(()));
    assert_eq!(
        validate(&release("1", triple, &HASH[1..])),
        Err(HASH_INVALID)
    );
    assert_eq!(
        validate(&release("1", triple, &format!("{HASH}0"))),
        Err(HASH_INVALID)
    );
    assert_eq!(
        validate(&release("1", triple, &HASH.to_ascii_uppercase())),
        Err(HASH_INVALID)
    );
}

/// A target past `TARGET_BYTES_MAX` bytes, or one no setup download names, is refused.
#[test]
fn a_target_past_its_bound_or_unnamed_is_refused() {
    assert_eq!(
        validate(&release("1", &"a".repeat(TARGET_BYTES_MAX + 1), HASH)),
        Err(TARGET_INVALID)
    );
    assert_eq!(
        validate(&release("1", "riscv64-unknown-linux-gnu", HASH)),
        Err(TARGET_INVALID)
    );
    for triple in TARGETS {
        assert!(triple.len() <= TARGET_BYTES_MAX);
        assert_eq!(validate(&release("1", triple, HASH)), Ok(()));
    }
}

/// A Python version of `PYTHON_BYTES_MAX` bytes passes and one byte more is refused.
#[test]
fn a_python_past_its_bound_is_refused() {
    let at = "3".repeat(PYTHON_BYTES_MAX);
    let past = "3".repeat(PYTHON_BYTES_MAX + 1);
    assert_eq!(validate(&uv_tool("graphifyy", "1.0", &at, 10)), Ok(()));
    assert_eq!(
        validate(&uv_tool("graphifyy", "1.0", &past, 10)),
        Err(TARGET_INVALID)
    );
}

/// A self-update of more than `ARGS_MAX` arguments is refused, and every bundled list fits.
#[test]
fn self_update_args_past_their_bound_are_refused() {
    let many = vec!["update"; ARGS_MAX + 1];
    assert_eq!(validate(&update(&many)), Err(TEMPLATE_MISMATCH));
    for allowed in SELF_UPDATE_ARGS_ALLOWED {
        assert!(!allowed.is_empty() && allowed.len() <= ARGS_MAX);
        assert!(allowed.iter().all(|arg| word(arg)));
    }
}

/// An npm install of more than `NPM_FLAGS_MAX` flags is refused, and every bundled flag
/// passes the option check.
#[test]
fn npm_flags_past_their_bound_are_refused() {
    let many = vec!["--ignore-scripts"; NPM_FLAGS_MAX + 1];
    assert_eq!(validate(&npm("pi", &many)), Err(TEMPLATE_MISMATCH));
    for flag in NPM_FLAGS_ALLOWED {
        assert!(option(flag), "{flag}");
    }
}

fn powershell(triple: &str) -> InstallRecipe {
    InstallRecipe::PowershellArchive {
        version: "7.6.11".to_owned(),
        target: triple.to_owned(),
        sha256: HASH.to_owned(),
    }
}

/// A PowerShell archive is one of a Windows target: every other target is refused.
#[test]
fn powershell_is_downloaded_for_windows_alone() {
    for triple in TARGETS {
        let wanted = if triple.contains("windows") {
            Ok(())
        } else {
            Err(TARGET_INVALID)
        };
        assert_eq!(validate(&powershell(triple)), wanted, "{triple}");
    }
}

/// The paths of one download below a folder. Inputs: the folder, the source and the member.
fn download_paths(folder: &Path, source: &str, member: Option<&str>) -> InstallPaths {
    InstallPaths {
        archive: Some(folder.join("archive")),
        out: Some(folder.join("out")),
        source: Some(source.to_owned()),
        member: member.map(str::to_owned),
        ..InstallPaths::default()
    }
}

fn words(step: &Step) -> Vec<String> {
    let text = |word: &std::ffi::OsString| word.to_str().expect("text").to_owned();
    step.args.iter().map(text).collect()
}

/// A Windows target's archive is fetched over https alone, listed, then unpacked as the zip it
/// is, each by the system's own program; PowerShell, over 100 MB, has longer to arrive.
#[test]
fn a_windows_download_is_fetched_over_https_listed_and_unpacked() {
    let folder = std::env::temp_dir();
    let (archive, out) = (folder.join("archive"), folder.join("out"));
    let (archive, out) = (archive.to_str().unwrap(), out.to_str().unwrap());
    let source = "https://example.test/tool.zip";
    let triple = "x86_64-pc-windows-msvc";
    let node = InstallRecipe::NodeArchive {
        version: "26.13.1".to_owned(),
        target: triple.to_owned(),
        sha256: HASH.to_owned(),
    };
    for (recipe, member, seconds) in [
        (release("0.13.5", triple, HASH), Some("uv.exe"), "300"),
        (node, None, "300"),
        (powershell(triple), None, "900"),
    ] {
        let built = steps(&recipe, &download_paths(&folder, source, member)).expect("steps");
        let programs: Vec<_> = built.iter().map(|step| step.program.clone()).collect();
        assert_eq!(programs, [curl_path(), tar_path(), tar_path()]);
        let fetch = [
            "-q",
            "-fsSL",
            "--proto",
            "=https",
            "--max-filesize",
            "134217728",
            "--max-time",
            seconds,
            "-o",
            archive,
            source,
        ];
        assert_eq!(words(&built[0]), fetch);
        assert_eq!(words(&built[1]), ["-tPf", archive]);
        let mut unpack = vec![
            "--no-same-owner",
            "--no-same-permissions",
            "-xf",
            archive,
            "-C",
            out,
        ];
        unpack.extend(member);
        assert_eq!(words(&built[2]), unpack);
    }
    for (triple, member) in [(triple, "uv"), ("aarch64-apple-darwin", "uv.exe")] {
        let paths = download_paths(&folder, source, Some(member));
        let refused = steps(&release("0.13.5", triple, HASH), &paths);
        assert_eq!(refused, Err(TEMPLATE_MISMATCH), "{triple} {member}");
    }
}

/// The system's own curl and tar, started with the fixed environment alone, fetch, list and
/// unpack a zip, and a download that is not there fails.
#[cfg(not(target_os = "linux"))]
#[test]
fn the_systems_curl_and_tar_fetch_list_and_unpack_a_zip() {
    let temp = tempfile::tempdir().expect("a folder");
    let folder = temp.path();
    let packed = zip(&[
        ("pwsh.exe", PLAIN, b"MZ one"),
        ("Modules/a b/c.psd1", PLAIN, b"two"),
    ]);
    std::fs::write(folder.join("made.zip"), packed).expect("the archive");
    std::fs::create_dir(folder.join("out")).expect("the out folder");
    let limit = std::time::Duration::from_secs(60);
    let ran = |step: &Step| run(step, &system_env(), folder, limit).map(|ran| ran.code);
    let steps_from = |name: &str| {
        let source = url::Url::from_file_path(folder.join(name)).expect("an address");
        let paths = download_paths(folder, source.as_str(), None);
        steps(&powershell("x86_64-pc-windows-msvc"), &paths).expect("steps")
    };
    assert_eq!(ran(&steps_from("gone.zip")[0]), Ok(1));
    let built = steps_from("made.zip");
    assert_eq!(ran(&built[0]), Ok(0));
    let named = steps::check_names(&built[1], &system_env(), folder, limit);
    assert_eq!(named, Ok(()));
    assert_eq!(ran(&built[2]), Ok(0));
    let held = |name: &str| std::fs::read(folder.join("out").join(name)).expect(name);
    assert_eq!(held("pwsh.exe"), b"MZ one");
    assert_eq!(held("Modules/a b/c.psd1"), b"two");
}

/// A listing whose program ended well while its output is still open, so that more names could
/// follow, is refused; the same names with the output closed are not.
#[cfg(target_os = "macos")]
#[test]
fn a_listing_that_did_not_reach_its_end_is_refused() {
    let listing = |line: &str| {
        let step = Step {
            program: "/usr/bin/perl".into(),
            args: vec!["-MPOSIX".into(), "-e".into(), line.into()],
            env: Vec::new(),
        };
        let limit = std::time::Duration::from_secs(60);
        steps::check_names(&step, &system_env(), Path::new("/"), limit)
    };
    let said = "$| = 1; print qq(good.txt\\n);";
    assert_eq!(listing(said), Ok(()));
    let held = format!("{said} if (fork == 0) {{ POSIX::setsid(); sleep 6; }}");
    assert_eq!(listing(&held), Err(TEMPLATE_MISMATCH));
}

/// An archive with one name that leads out of its folder, or that Windows would change or
/// cannot hold, is refused from the system tar's own listing, before anything is unpacked. So
/// are an empty archive and a file that is none.
#[cfg(not(target_os = "linux"))]
#[test]
fn an_archive_with_a_name_windows_cannot_hold_is_refused() {
    let temp = tempfile::tempdir().expect("a folder");
    let archive = temp.path().join("archive");
    let listed = |bytes: &[u8]| {
        std::fs::write(&archive, bytes).expect("the archive");
        let paths = download_paths(temp.path(), "file:///made.zip", None);
        let built = steps(&powershell("x86_64-pc-windows-msvc"), &paths).expect("steps");
        let limit = std::time::Duration::from_secs(60);
        steps::check_names(&built[1], &system_env(), temp.path(), limit)
    };
    let holding = |name: &str| zip(&[("good.txt", PLAIN, b"1"), (name, PLAIN, b"2")]);
    for good in ["a/b.txt", "folder/", "con-man.txt", "pwsh.exe"] {
        assert_eq!(listed(&holding(good)), Ok(()), "{good}");
    }
    assert_eq!(listed(&zip(&[("to", LINK, b"good.txt")])), Ok(()));
    for bad in [
        "../out.txt",
        "a/../../out.txt",
        "/out.txt",
        "C:/out.txt",
        "a\\..\\out.txt",
        "a:stream",
        "nul",
        "a/CON.txt",
        "a./b",
        "a /b",
        "what?.txt",
        "a\nb",
    ] {
        assert_eq!(listed(&holding(bad)), Err(TEMPLATE_MISMATCH), "{bad:?}");
    }
    assert_eq!(listed(&zip(&[])), Err(TEMPLATE_MISMATCH));
    assert_eq!(listed(b"no archive"), Err(TEMPLATE_MISMATCH));
}
