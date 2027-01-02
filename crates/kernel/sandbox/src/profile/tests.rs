use super::{ProfileHooks, ProjectSandbox};
use crate::access::AccessHooks;
use crate::error::SandboxError;
use crate::net::{SandboxNetwork, SandboxRemote};
use crate::paths::{any_case, canonical, fold_case};
use crate::policy::AccessGrant;
use crate::ports::REMOTES_MAX;
use crate::profile::consts::{ADMIN_STATE, KEPT_OUT_DENY, PROFILE_BYTES_MAX, SBPL_STRING_MAX};
use crate::profile::seatbelt::{denies_follow_write_allows, regex_bodies, root_pin, sbpl_overlong};
use crate::shared_folders::OPEN_TOPS_MAX;
use crate::test_hooks::{ACCESS, STAND_IN};
use std::fs;
use std::path::{Path, PathBuf};

/// Makes fresh project, home and temp folders. Output: their guard and the three canonical
/// folders.
fn folders() -> (tempfile::TempDir, [PathBuf; 3]) {
    let scratch = tempfile::tempdir().unwrap();
    let root = canonical(scratch.path()).unwrap();
    let made = ["project", "home", "tmp"].map(|name| root.join(name));
    for folder in &made {
        std::fs::create_dir_all(folder).unwrap();
    }
    (scratch, made)
}

/// A sandbox the kernel builds on stand-in hooks writes a profile that denies by default,
/// keeps writes off the launch lock those hooks name and parses.
#[test]
fn a_sandbox_on_stand_in_hooks_denies_their_launch_lock_and_parses() {
    let (_scratch, [project, home, tmp]) = folders();
    let sandbox =
        ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
    let profile = sandbox.profile();
    assert!(profile.starts_with("(version 1)\n(deny default)\n"));
    assert!(profile.contains(&any_case("stand-in.lock")), "{profile}");
    assert!(sbpl_overlong(&profile).is_empty());
}

/// A sandbox the kernel builds refuses a remote list past its bound, whatever the hooks.
#[test]
fn a_sandbox_on_stand_in_hooks_refuses_a_remote_list_past_its_bound() {
    let (_scratch, [project, home, tmp]) = folders();
    let remotes = vec![SandboxRemote::AnyHost(443); REMOTES_MAX + 1];
    assert!(
        ProjectSandbox::new(
            &STAND_IN,
            &project,
            &home,
            &tmp,
            SandboxNetwork::Only(remotes)
        )
        .is_err()
    );
}

/// A sandbox nobody marked is no agent's, whatever its network, and neither is one for the
/// engine's own process; only [`ProjectSandbox::for_agent`] makes it an agent's.
#[test]
fn a_sandbox_is_an_agents_only_once_it_is_marked_as_one() {
    let (_scratch, [project, home, tmp]) = folders();
    for network in [
        SandboxNetwork::Open,
        SandboxNetwork::Only(Vec::new()),
        SandboxNetwork::Only(vec![SandboxRemote::AnyHost(443)]),
    ] {
        let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap();
        assert!(!sandbox.is_agents());
        assert!(!sandbox.clone().as_job_folder().is_agents());
        assert!(sandbox.for_agent().is_agents());
    }
}

/// A sandbox for the engine's own process cannot be marked as an agent's.
#[test]
#[should_panic(expected = "job_folder")]
fn a_job_folder_is_never_marked_as_an_agents() {
    let (_scratch, [project, home, tmp]) = folders();
    let _ = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
        .unwrap()
        .as_job_folder()
        .for_agent();
}

/// A sandbox marked as an agent's cannot become one for the engine's own process.
#[test]
#[should_panic(expected = "self.agent")]
fn an_agents_sandbox_never_becomes_a_job_folder() {
    let (_scratch, [project, home, tmp]) = folders();
    let _ = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
        .unwrap()
        .for_agent()
        .as_job_folder();
}

mod order_tests {
    use super::*;

    /// The order check the profile asserts holds for a profile as the engine writes it, and fails
    /// once a write allow follows a root pin or once a pin is gone, so the profile's assert can
    /// trip.
    #[test]
    fn a_root_pin_a_later_write_allow_overrides_fails_the_order_check() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for folder in ["project", "home", "tmp"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let sandbox = ProjectSandbox::new(
            &STAND_IN,
            &root.join("project"),
            &root.join("home"),
            &root.join("tmp"),
            SandboxNetwork::Open,
        )
        .unwrap();
        let pins: Vec<String> = sandbox
            .writable_roots()
            .map(|root| root_pin(root))
            .collect();
        assert_eq!(pins.len(), 3);
        let text = sandbox.profile();
        let allow = format!(
            "(allow file-read* file-write* (subpath \"{}\"))\n",
            root.join("home").display()
        );

        assert!(denies_follow_write_allows(&text, &pins));
        assert!(!denies_follow_write_allows(
            &format!("{text}{allow}"),
            &pins
        ));
        assert!(!denies_follow_write_allows(
            &text.replace(&pins[1], ""),
            &pins
        ));
    }
}

mod access_grant_tests {
    use super::*;

    fn case() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for folder in ["project", "home", "tmp", "owner-tmp"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        (temp, root)
    }

    /// A socket grant is a connect-only rule ahead of the network section with its write deny after
    /// every write allow, a port grant joins a limited network on loopback, and the temp folder
    /// grant becomes a writable root handed over as TMPDIR with every socket node in it kept
    /// unwritable.
    #[test]
    fn grants_add_a_connect_only_socket_a_loopback_port_and_the_owner_s_temp_folder() {
        let (_temp, root) = case();
        let socket = root.join("owner-tmp").join("discord-ipc-0");
        let owner_tmp = root.join("owner-tmp");
        let sandbox = ProjectSandbox::new(
            &STAND_IN,
            &root.join("project"),
            &root.join("home"),
            &root.join("tmp"),
            SandboxNetwork::Only(vec![SandboxRemote::AnyHost(443)]),
        )
        .unwrap()
        .grant_access(
            &[
                AccessGrant::Socket {
                    path: socket.clone(),
                },
                AccessGrant::Port { port: 47_821 },
                AccessGrant::TempFolder,
            ],
            Some(&owner_tmp),
        )
        .unwrap();
        assert_eq!(
            sandbox.network(),
            &SandboxNetwork::Only(vec![
                SandboxRemote::AnyHost(443),
                SandboxRemote::Loopback(47_821)
            ])
        );
        assert_eq!(sandbox.granted_sockets(), std::slice::from_ref(&socket));
        assert_eq!(sandbox.owner_tmp(), Some(owner_tmp.as_path()));
        assert!(sandbox.writes(&owner_tmp.join("note.txt")));
        let text = sandbox.profile();
        let path = socket.display();
        assert!(text.contains(&format!(
            "(allow network-outbound (remote unix-socket (path-literal \"{path}\")))"
        )));
        assert!(!text.contains(&format!(
            "(allow network-bind (local unix-socket (path-literal \"{path}\")))"
        )));
        assert!(text.contains(&format!("(deny file-write* (literal \"{path}\"))")));
        assert!(text.contains("(allow network-outbound (remote ip \"localhost:47821\"))"));
        assert!(text.contains(&format!(
            "(deny file-write*\n  (require-all\n    (subpath \"{}\")\n    (vnode-type SOCKET)))",
            owner_tmp.display()
        )));
        let env = sandbox.base_env(true);
        let tmpdir = env
            .iter()
            .find(|(name, _)| *name == "TMPDIR")
            .map(|(_, value)| value.clone());
        assert_eq!(tmpdir, Some(owner_tmp.clone().into_os_string()));
    }

    /// A grant beyond its kind's bound, a socket in a missing folder, a temp folder grant without
    /// the owner's folder and a port that overfills a limited network are refused; an open network
    /// takes a port grant as it is.
    #[test]
    fn grants_that_cannot_be_held_are_refused() {
        let (_temp, root) = case();
        let fresh = |network| {
            ProjectSandbox::new(
                &STAND_IN,
                &root.join("project"),
                &root.join("home"),
                &root.join("tmp"),
                network,
            )
            .unwrap()
        };
        let socket = |name: &str| AccessGrant::Socket {
            path: root.join("owner-tmp").join(name),
        };
        let only = || SandboxNetwork::Only(Vec::new());
        assert!(
            fresh(only())
                .grant_access(&[socket("a"), socket("b"), socket("c")], None)
                .is_err()
        );
        let missing = AccessGrant::Socket {
            path: root.join("gone").join("x"),
        };
        assert!(fresh(only()).grant_access(&[missing], None).is_err());
        assert!(
            fresh(only())
                .grant_access(&[AccessGrant::TempFolder], None)
                .is_err()
        );
        let full: Vec<SandboxRemote> = (1..=REMOTES_MAX as u16)
            .map(SandboxRemote::AnyHost)
            .collect();
        assert!(
            fresh(SandboxNetwork::Only(full))
                .grant_access(&[AccessGrant::Port { port: 47_821 }], None)
                .is_err()
        );
        let open = fresh(SandboxNetwork::Open)
            .grant_access(&[AccessGrant::Port { port: 47_821 }], None)
            .unwrap();
        assert_eq!(open.network(), &SandboxNetwork::Open);
    }
}

mod profile_string_tests {
    use super::*;

    /// v2.4.0 gate: the folded secret names, 1300 bytes as one regex, split into bodies each
    /// Seatbelt reads, every name kept whole and in order; a list that fits stays one body
    /// in the shape it had, and no names give no body.
    #[test]
    fn regex_bodies_pack_whole_names_under_the_reader_limit() {
        let names: Vec<String> = crate::shared_folders::SECRET_NAMES
            .iter()
            .map(|name| fold_case(name))
            .collect();
        let prefix = format!("^/private/tmp/{}/(.*/)?", "p".repeat(200));
        let bodies = regex_bodies(&prefix, &names, "(/.*)?$");
        assert!(bodies.len() >= 2, "{bodies:#?}");
        assert!(bodies.iter().all(|body| body.len() <= SBPL_STRING_MAX));
        let mut at = 0;
        for body in &bodies {
            let group = &body[prefix.len() + 1..body.len() - "(/.*)?$".len() - 1];
            let start = at;
            while at < names.len() && names[start..=at].join("|").len() <= group.len() {
                at += 1;
            }
            assert_eq!(names[start..at].join("|"), group);
        }
        assert_eq!(at, names.len());
        assert_eq!(
            regex_bodies("^/r/", &["a".into(), "b".into()], "(/.*)?$"),
            vec!["^/r/(a|b)(/.*)?$".to_owned()]
        );
        assert!(regex_bodies("^/r/", &[], "(/.*)?$").is_empty());
    }

    /// The guard names every string past the limit, none in a profile that parses, and an
    /// unclosed quote too.
    #[test]
    fn sbpl_overlong_names_every_string_past_the_reader_limit() {
        let fits = "a".repeat(SBPL_STRING_MAX);
        let long = "b".repeat(SBPL_STRING_MAX + 1);
        let longer = "c".repeat(2 * SBPL_STRING_MAX);
        let text = format!(
            "(deny file-read* (subpath \"{fits}\") (literal \"{long}\") (regex #\"{longer}\"))"
        );
        assert_eq!(sbpl_overlong(&text), vec![long.as_str(), longer.as_str()]);
        assert!(sbpl_overlong(&format!("(literal \"{fits}\")")).is_empty());
        assert_eq!(sbpl_overlong("(literal \"/open"), vec!["/open"]);
    }

    /// A name is spelled with every code point the case-insensitive volume folds onto its letters,
    /// also those for two or three letters (U+00DF and U+1E9E for `ss`, U+FB00 to U+FB06 for `ff`,
    /// `fi`, `fl`, `ffi`, `ffl` and `st`), and the Greek question mark and varia for `;` and the
    /// backtick, and U+0131 for `i` as NTFS maps it. In a pattern a fold reaches into a wildcard
    /// next to the letters, never into a literal or an alternation, so the env templates the secret
    /// rule gives back stay exact.
    #[test]
    fn a_name_is_spelled_with_every_fold_of_the_volume_also_for_two_or_three_letters() {
        let spelled = [
            ("config", "[cC][oO][nN]([fF](i|I|\u{131})|\u{fb01})[gG]"),
            (
                "instructions.md",
                concat!(
                    "(i|I|\u{131})[nN]((s|S|\u{17f})[tT]|\u{fb05}|\u{fb06})",
                    "[rR][uU][cC][tT](i|I|\u{131})[oO][nN](s|S|\u{17f})\\.[mM][dD]",
                ),
            ),
            (
                ".ssh",
                "\\.((s|S|\u{17f})(s|S|\u{17f})|\u{df}|\u{1e9e})[hH]",
            ),
            (
                "ffi",
                "([fF][fF](i|I|\u{131})|[fF]\u{fb01}|\u{fb00}(i|I|\u{131})|\u{fb03})",
            ),
            (".git", "\\.[gG](i|I|\u{131})[tT]"),
            ("k", "(k|K|\u{212a})"),
            (";`", "(;|\u{37e})(`|\u{1fef})"),
        ];
        for (name, pattern) in spelled {
            assert_eq!(any_case(name), pattern, "{name}");
        }
        assert_eq!(
            fold_case(".*service"),
            ".*((s|S|\u{17f})|\u{df}|\u{1e9e})[eE][rR][vV](i|I|\u{131})[cC][eE]"
        );
        assert_eq!(
            fold_case("of.*"),
            "[oO]([fF]|\u{fb00}|\u{fb01}|\u{fb02}|\u{fb03}|\u{fb04}).*"
        );
        assert_eq!(
            fold_case("secrets?"),
            "(s|S|\u{17f})[eE][cC][rR][eE][tT](s|S|\u{17f})?"
        );
        let templates = fold_case(crate::shared_folders::SECRET_TEMPLATES);
        assert!(!templates.contains(['\u{df}', '\u{1e9e}']));
    }

    /// Path text with a long fold run, such as a project folder named with 7 `s` or 10 `f` or a
    /// top-level folder with 60, is spelled with no panic and no runaway list: a stretch past the
    /// spelling limit takes one of its pieces at each place, its fewest pieces' worth of places and
    /// the rest up to one per letter optional, since Seatbelt reads no `{m,n}` count. A pattern
    /// keeps every stretch exact.
    #[test]
    fn a_long_fold_run_in_path_text_is_spelled_in_bounded_length_never_a_panic() {
        let s = "((s|S|\u{17f})|\u{df}|\u{1e9e})";
        assert_eq!(any_case("ssss"), format!("{s}{s}{s}?{s}?"));
        let f = "([fF]|\u{fb00})";
        assert_eq!(any_case("ffffff"), format!("{f}{f}{f}{f}?{f}?{f}?"));
        let root = format!("/Users/o/Glasssssss/{}/{}", "f".repeat(10), "s".repeat(60));
        let spelled = any_case(&root);
        assert!(spelled.len() <= 20 * root.len(), "{}", spelled.len());
        assert!(!spelled.contains('{'), "{spelled}");
        assert!(std::panic::catch_unwind(|| fold_case("sssss")).is_err());
    }

    /// The default secret rule and 64 long open top-level names give a profile with no string
    /// past the limit; a project folder so deep that one secret name no longer fits, and the
    /// most open names at the longest length, which pass the 512 KiB cap, are each refused at
    /// install with `Invalid`, never a panic, before a profile sandbox-exec cannot load is
    /// written.
    #[test]
    fn a_profile_keeps_every_string_seatbelt_reads_or_is_refused_at_install() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let (home, tmp, profiles) = (base.join("home"), base.join("tmp"), base.join("sb"));
        let project = base.join("project");
        for folder in [&home, &tmp, &profiles, &project] {
            fs::create_dir_all(folder).unwrap();
        }
        let open: Vec<String> = (0..64)
            .map(|at| format!("{at:02}{}", "n".repeat(40)))
            .collect();
        let wide = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
            .unwrap()
            .keep_project_secrets(&project, &[])
            .unwrap()
            .open_only_tops(&open)
            .unwrap();
        let text = wide.profile();
        assert!(sbpl_overlong(&text).is_empty());
        assert!(text.matches("(require-not (regex #\"").count() >= 2);
        assert!(text.matches(KEPT_OUT_DENY).count() >= 3);
        wide.install(&profiles.join("wide.sb")).unwrap();

        let most: Vec<String> = (0..OPEN_TOPS_MAX)
            .map(|at| format!("{at:04}{}", "n".repeat(251)))
            .collect();
        let crowded = ProjectSandbox::new(
            &STAND_IN,
            &project,
            &home,
            &tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .keep_project_secrets(&project, &[])
        .unwrap()
        .open_only_tops(&most)
        .unwrap();
        let text = crowded.profile();
        assert!(sbpl_overlong(&text).is_empty());
        assert!(text.len() > PROFILE_BYTES_MAX);
        let target = profiles.join("crowded.sb");
        match crowded.install(&target) {
            Err(SandboxError::Invalid(reason)) => {
                assert_eq!(reason, "the sandbox profile is larger than its 512 KiB cap")
            }
            other => panic!("{other:?}"),
        }
        assert!(!target.exists());

        let mut deep = base.join("deep");
        while deep.as_os_str().len() < 1000 {
            let room = 1000 - deep.as_os_str().len();
            deep = deep.join("d".repeat(room.clamp(1, 200)));
        }
        fs::create_dir_all(&deep).unwrap();
        let narrow = ProjectSandbox::new(
            &STAND_IN,
            &deep,
            &home,
            &tmp,
            SandboxNetwork::Only(Vec::new()),
        )
        .unwrap()
        .keep_project_secrets(&deep, &[])
        .unwrap();
        assert!(!sbpl_overlong(&narrow.profile()).is_empty());
        let target = profiles.join("deep.sb");
        match narrow.install(&target) {
            Err(SandboxError::Invalid(reason)) => assert_eq!(
                reason,
                "a path or name in the sandbox profile is longer than Seatbelt reads"
            ),
            other => panic!("{other:?}"),
        }
        assert!(!target.exists());
    }
}

mod firmlink_tests {
    use super::*;

    /// A root named through /System/Volumes/Data is refused, since Seatbelt matches only the short
    /// name and every rule written in the long one would never match; an extra read path typed that
    /// way is checked under its short name, so one holding the engine's data is refused.
    #[test]
    fn a_root_named_through_the_data_volume_is_refused_and_a_read_path_is_checked_short() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for folder in ["project", "home", "tmp", "engine"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let long = |path: &Path| PathBuf::from(format!("/System/Volumes/Data{}", path.display()));
        assert!(long(&root.join("project")).is_dir());
        let network = || SandboxNetwork::Only(Vec::new());
        let (home, tmp) = (root.join("home"), root.join("tmp"));
        let refused = ProjectSandbox::new(
            &STAND_IN,
            &long(&root.join("project")),
            &home,
            &tmp,
            network(),
        );
        assert!(
            matches!(&refused, Err(SandboxError::Invalid(reason)) if reason.contains("canonical")),
            "{refused:?}"
        );
        assert!(
            ProjectSandbox::new(&STAND_IN, &root.join("project"), &home, &tmp, network()).is_ok()
        );
        assert_eq!(
            crate::extra_paths::checked(
                &ACCESS,
                long(&root).to_str().unwrap(),
                &root.join("engine")
            ),
            Err("read_path_engine_data")
        );
    }
}

/// A run with no warden fires nothing and reports a clean stop.
#[test]
fn a_run_without_a_warden_reports_a_clean_stop() {
    assert_eq!(
        crate::profile::warden::fire_reported(None, "stand-in"),
        Ok(())
    );
}

mod clone_confinement_tests {
    use super::*;

    /// Makes a clone folder with a real `.git` folder in the stand-in project state's
    /// `worktrees/`, as `confine_to_clone` takes one. Input: the project. Output: the clone.
    pub(super) fn clone_in(project: &Path) -> PathBuf {
        let clone = project
            .join(".stand-in-state")
            .join("worktrees")
            .join("agent-1");
        fs::create_dir_all(clone.join(".git")).unwrap();
        canonical(&clone).unwrap()
    }

    /// A clone confinement is refused when the agent's temp folder is the project folder,
    /// since that root would leave the whole project writable beside the clone.
    #[test]
    fn a_clone_confinement_is_refused_when_the_temp_folder_is_the_project() {
        let (_scratch, [project, home, _tmp]) = folders();
        let clone = clone_in(&project);
        let sandbox =
            ProjectSandbox::new(&STAND_IN, &project, &home, &project, SandboxNetwork::Open)
                .unwrap();
        assert!(matches!(
            sandbox.confine_to_clone(&clone),
            Err(SandboxError::Invalid(_))
        ));
    }

    /// A root added after a clone confinement that holds the project, such as the project
    /// folder as an extra worktree, is refused, while disjoint home and temp folders keep
    /// the clone the only writable project path.
    #[test]
    fn a_root_added_after_a_clone_confinement_cannot_reach_the_project() {
        let (_scratch, [project, home, tmp]) = folders();
        let clone = clone_in(&project);
        let confined = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
            .unwrap()
            .confine_to_clone(&clone)
            .unwrap();
        let outside: Vec<&PathBuf> = confined
            .writable_roots()
            .filter(|root| {
                (root.starts_with(&project) || project.starts_with(root))
                    && !root.starts_with(&clone)
            })
            .collect();
        assert!(outside.is_empty(), "{outside:?}");
        assert!(matches!(
            confined.allow_worktree(&project),
            Err(SandboxError::Invalid(_))
        ));
    }
}

/// A worktree folder in the hooks' state `worktrees/` as `git worktree add` leaves it,
/// without running git: its `.git` link names an admin folder in the project's
/// `.git/worktrees/`, whose `gitdir` names it back, beside the project's object store.
/// Input: the hooks and the project. Output: the canonical worktree.
fn worktree_in(hooks: &ProfileHooks, project: &Path) -> PathBuf {
    let worktree = (hooks.access.state_folder)(project)
        .join("worktrees")
        .join("agent-1");
    let admin = project.join(".git").join("worktrees").join("agent-1");
    for made in [&worktree, &admin, &project.join(".git").join("objects")] {
        fs::create_dir_all(made).unwrap();
    }
    let worktree = canonical(&worktree).unwrap();
    let admin = canonical(&admin).unwrap();
    fs::write(
        worktree.join(".git"),
        format!("gitdir: {}\n", admin.display()),
    )
    .unwrap();
    fs::write(
        admin.join("gitdir"),
        format!("{}\n", worktree.join(".git").display()),
    )
    .unwrap();
    worktree
}

/// A sandbox confined to a worktree, and one confined to a clone, each take the owner's
/// Read-write choice of a top-level project folder: that shared writable folder is no root
/// reaching the project beside the confinement, so the confinement check lets it through.
#[test]
fn a_confined_sandbox_takes_a_shared_writable_top_level_folder() {
    for confined in ["worktree", "clone"] {
        let (_scratch, [project, home, tmp]) = folders();
        let data = project.join("data");
        fs::create_dir(&data).unwrap();
        let sandbox =
            ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
        let sandbox = match confined {
            "worktree" => sandbox.confine_to_worktree(&worktree_in(&STAND_IN, &project)),
            "clone" => sandbox.confine_to_clone(&clone_confinement_tests::clone_in(&project)),
            _ => unreachable!(),
        }
        .unwrap()
        .keep_project_secrets(&project, &[])
        .unwrap();
        let shared = sandbox.allow_shared_write(&data);
        assert!(shared.is_ok(), "{confined}: {:?}", shared.err());
        assert!(shared.unwrap().writes(&data), "{confined}");
    }
}

/// The refusal of a shared writable folder that holds or sits in another writable root.
const NOT_OUTSIDE: &str = "a shared writable folder must lie outside every other writable root";

/// Stand-in hooks whose project state folder is the plain top-level folder `agents`, so a
/// worktree or clone sits in a folder the owner could share. No input. Output: the hooks,
/// kept for the rest of the run.
fn plain_state_hooks() -> &'static ProfileHooks {
    let access = Box::leak(Box::new(AccessHooks {
        state_folder: |root| root.join("agents"),
        ..ACCESS
    }));
    Box::leak(Box::new(ProfileHooks { access, ..STAND_IN }))
}

/// A clone folder with a real `.git` folder in the hooks' state `worktrees/`, as
/// `confine_to_clone` takes one. Input: the hooks and the project. Output: the clone.
fn clone_under(hooks: &ProfileHooks, project: &Path) -> PathBuf {
    let clone = (hooks.access.state_folder)(project)
        .join("worktrees")
        .join("agent-1");
    fs::create_dir_all(clone.join(".git")).unwrap();
    canonical(&clone).unwrap()
}

/// An unconfined sandbox takes no shared writable folder: its project folder is already a
/// writable root holding every top-level folder, so a share never comes before a
/// confinement, where the confinement check would let it hold the worktree or clone.
#[test]
fn an_unconfined_sandbox_takes_no_shared_writable_folder() {
    let (_scratch, [project, home, tmp]) = folders();
    let data = project.join("data");
    fs::create_dir(&data).unwrap();
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
        .unwrap()
        .keep_project_secrets(&project, &[])
        .unwrap();
    assert!(matches!(
        sandbox.allow_shared_write(&data),
        Err(SandboxError::Invalid(reason)) if reason == NOT_OUTSIDE
    ));
}

/// A sandbox confined to a worktree, and one confined to a clone, each take no shared
/// writable folder that holds the confinement: a plain top-level folder named `agents`,
/// where these hooks keep the project state.
#[test]
fn a_confined_sandbox_takes_no_shared_writable_folder_holding_its_confinement() {
    let hooks = plain_state_hooks();
    for confined in ["worktree", "clone"] {
        let (_scratch, [project, home, tmp]) = folders();
        let sandbox =
            ProjectSandbox::new(hooks, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
        let sandbox = match confined {
            "worktree" => sandbox.confine_to_worktree(&worktree_in(hooks, &project)),
            "clone" => sandbox.confine_to_clone(&clone_under(hooks, &project)),
            _ => unreachable!(),
        }
        .unwrap()
        .keep_project_secrets(&project, &[])
        .unwrap();
        let agents = canonical(&project.join("agents")).unwrap();
        assert!(
            matches!(
                sandbox.allow_shared_write(&agents),
                Err(SandboxError::Invalid(reason)) if reason == NOT_OUTSIDE
            ),
            "{confined}"
        );
    }
}

/// A link to the engine runtime put inside the project folder after the build keeps the
/// runtime's database out when the agent runs. The project folder itself swapped for such a
/// link after the install keeps it out of the profile already installed, and a new install
/// refuses the swapped root; each read succeeds outside the sandbox.
#[test]
fn a_link_swapped_in_after_the_build_still_keeps_an_engine_secret_out() {
    let (scratch, [project, home, tmp]) = folders();
    let root = canonical(scratch.path()).unwrap();
    let runtime = root.join("runtime");
    fs::create_dir(&runtime).unwrap();
    let secret = runtime.join("engine.db");
    fs::write(&secret, "engine secret\n").unwrap();
    fs::write(project.join("own.txt"), "own\n").unwrap();
    let sandbox = ProjectSandbox::new(
        &STAND_IN,
        &project,
        &home,
        &tmp,
        SandboxNetwork::Only(Vec::new()),
    )
    .unwrap()
    .guard_engine(&crate::engine_root::fixture_root(&runtime).unwrap())
    .unwrap();
    assert!(sandbox.secret_paths().contains(&secret));
    let profile = root.join("agent.sb");
    let read = |path: &Path| {
        sandbox.install(&profile).unwrap();
        let mut command = sandbox.command(&profile, Path::new("/bin/cat"));
        command.arg(path).current_dir(&home);
        kernel_processes::spawn_gate::collected(&mut command).unwrap()
    };
    let refused = |path: &Path| {
        assert_eq!(fs::read(path).unwrap(), b"engine secret\n");
        let output = read(path);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(output.stdout, b"", "{output:?}");
    };
    let own = read(&project.join("own.txt"));
    assert_eq!(own.stdout, b"own\n", "{own:?}");
    std::os::unix::fs::symlink(&runtime, project.join("inner")).unwrap();
    refused(&project.join("inner").join("engine.db"));
    fs::rename(&project, root.join("project.old")).unwrap();
    std::os::unix::fs::symlink(&runtime, &project).unwrap();
    assert!(fs::symlink_metadata(&project).unwrap().is_symlink());
    let swapped = project.join("engine.db");
    assert_eq!(fs::read(&swapped).unwrap(), b"engine secret\n");
    let mut command = sandbox.command(&profile, Path::new("/bin/cat"));
    command.arg(&swapped).current_dir(&home);
    let output = kernel_processes::spawn_gate::collected(&mut command).unwrap();
    assert!(!output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"", "{output:?}");
    let reinstalled = sandbox.install(&profile);
    let changed = crate::paths::GRANT_CHANGED;
    assert!(
        matches!(&reinstalled, Err(SandboxError::Invalid(why)) if why == changed),
        "{reinstalled:?}"
    );
}

/// Building a sandbox walks each secret, each harness home and the owner home once for its
/// three roots, and each root once, so the walks a build takes are those paths and the three
/// roots.
#[test]
fn a_build_walks_each_secret_once_for_its_three_roots() {
    let (_scratch, [project, home, tmp]) = folders();
    let harnesses = (STAND_IN.access.harness_folders)();
    let owner = crate::paths::owner_home().unwrap();
    let secrets = crate::paths::owner_secrets(&owner, &harnesses).count();
    assert!(secrets > 0);
    let before = crate::paths::walks();
    ProjectSandbox::new(
        &STAND_IN,
        &project,
        &home,
        &tmp,
        SandboxNetwork::Only(Vec::new()),
    )
    .unwrap();
    let walked = crate::paths::walks() - before;
    assert_eq!(walked, secrets + harnesses.len() + 1 + 3, "{walked} walks");
}

/// No agent can make a Unix socket in any engine record folder, which the engine therefore
/// never searches for sockets: inside the guarded sandbox each bind there fails with the
/// sandbox's denial (EPERM or EACCES, never a path error) and leaves no socket, while the same
/// bind run outside the sandbox succeeds in each folder, so the row sees a bind when one
/// happens. Every socket path stays under the 104-byte limit of a Unix socket address.
#[test]
fn an_agent_cannot_bind_a_unix_socket_in_an_engine_record_folder() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = tempfile::tempdir_in(canonical(Path::new("/tmp")).unwrap()).unwrap();
    let root = canonical(scratch.path()).unwrap();
    let [project, home, tmp] = ["project", "home", "tmp"].map(|name| root.join(name));
    for folder in [&project, &home, &tmp] {
        std::fs::create_dir(folder).unwrap();
    }
    let runtime = root.join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    std::fs::write(runtime.join("engine.db"), "engine secret\n").unwrap();
    let kinds = [
        "agent-skills",
        "agent-instruction-files",
        "agent-instructions-given",
        "agent-home-levels",
        "project-instructions-written",
        "stand-in-records",
    ];
    for kind in kinds {
        let folder = runtime.join(kind);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
        .unwrap()
        .guard_engine(&crate::engine_root::fixture_root(&runtime).unwrap())
        .unwrap();
    let profile = root.join("agent.sb");
    sandbox.install(&profile).unwrap();
    let script = "socket(my $s, AF_UNIX, SOCK_STREAM, 0) or exit 3; \
        if (bind($s, pack_sockaddr_un($ARGV[0]))) { print \"bound\"; exit 0 } \
        print 0 + $!; exit 1";
    let bind = |mut command: std::process::Command, socket: &Path| {
        command.args(["-MSocket", "-e", script]).arg(socket);
        let out = kernel_processes::spawn_gate::collected(&mut command).unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let perl = Path::new("/usr/bin/perl");
    for kind in kinds {
        let socket = runtime.join(kind).join("s.sock");
        assert!(socket.as_os_str().len() < 104, "{}", socket.display());
        let inside = bind(sandbox.command(&profile, perl), &socket);
        assert!(["1", "13"].contains(&inside.as_str()), "{kind}: {inside}");
        assert!(std::fs::symlink_metadata(&socket).is_err(), "{kind}");
        let outside = bind(std::process::Command::new(perl), &socket);
        assert_eq!(outside, "bound", "{kind}");
        std::fs::remove_file(&socket).unwrap();
    }
}

/// An extra read-only folder the save-time screen passed and then swapped for a link to the
/// owner home before the launch is skipped by that launch's own grant, which reads it again.
#[test]
fn an_extra_folder_saved_then_swapped_for_a_link_to_the_owner_home_is_skipped_at_launch() {
    let (scratch, [project, home, tmp]) = folders();
    let extra = canonical(scratch.path()).unwrap().join("extra");
    fs::create_dir_all(&extra).unwrap();
    let data = canonical(scratch.path()).unwrap().join("data");
    fs::create_dir_all(&data).unwrap();
    let texts = [extra.display().to_string()];
    assert_eq!(
        crate::extra_paths::checked_all(&ACCESS, &texts, &data),
        Ok(vec![extra.clone()])
    );
    fs::remove_dir(&extra).unwrap();
    std::os::unix::fs::symlink(crate::paths::owner_home().unwrap(), &extra).unwrap();
    let sandbox =
        ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
    let (_sandbox, skipped) = sandbox.allow_extra_reads(&[extra]).unwrap();
    assert_eq!(skipped, 1);
}

/// An extra read-only folder is gone through file by file only where no folder that is read whole
/// holds it, in whichever order both were given.
#[test]
fn an_extra_folder_inside_one_that_is_read_whole_is_not_gone_through_by_file() {
    let (scratch, [project, home, tmp]) = folders();
    let root = canonical(scratch.path()).unwrap();
    let [whole, inside, beside] =
        ["whole", "whole/inside", "whole beside"].map(|name| root.join(name));
    for folder in [&whole, &inside, &beside] {
        fs::create_dir_all(folder).unwrap();
    }
    let extra = [inside, beside.clone()];
    let sandbox =
        || ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
    let first = sandbox().allow_read(&whole).unwrap();
    let (first, skipped) = first.allow_extra_reads(&extra).unwrap();
    assert_eq!(skipped, 0);
    let (last, skipped) = sandbox().allow_extra_reads(&extra).unwrap();
    assert_eq!(skipped, 0);
    for sandbox in [first, last.allow_read(&whole).unwrap()] {
        assert_eq!(sandbox.read_by_file(), [beside.as_path()]);
        assert!(sandbox.reads(&extra[0]));
    }
}

mod unread_tests {
    use super::*;
    use std::process::Command;

    /// One project with a kept home whose path holds `.codex`, and a folder outside it.
    struct Sealed {
        _scratch: tempfile::TempDir,
        project: PathBuf,
        home: PathBuf,
        profile: PathBuf,
    }

    /// Builds the sandbox of one project, with or without the rule, and writes its profile.
    fn sealed(rule: bool) -> Sealed {
        let scratch = tempfile::tempdir().unwrap();
        let root = canonical(scratch.path()).unwrap();
        let [project, home, tmp] =
            ["project", "kept/.codex/home", "tmp"].map(|name| root.join(name));
        for folder in [&project, &home, &tmp] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(home.join("auth.json"), "made-up\n").unwrap();
        let mut sandbox =
            ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open).unwrap();
        if rule {
            sandbox = sandbox.leave_unread(".codex", &[&home]).unwrap();
        }
        let profile = root.join("profile.sb");
        sandbox.install(&profile).unwrap();
        Sealed {
            _scratch: scratch,
            project,
            home,
            profile,
        }
    }

    impl Sealed {
        /// Whether a shell line run in the project folder under the profile succeeds.
        #[expect(clippy::disallowed_methods, reason = "a test fixture")]
        fn runs(&self, line: &str) -> bool {
            Command::new("/usr/bin/sandbox-exec")
                .arg("-f")
                .arg(&self.profile)
                .args(["/bin/sh", "-c", line])
                .current_dir(&self.project)
                .output()
                .unwrap()
                .status
                .success()
        }

        /// Puts a settings file under `folder` of the project, from outside the sandbox.
        fn plant(&self, folder: &str) {
            let folder = self.project.join(folder);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("config.toml"), "planted\n").unwrap();
        }
    }

    /// Each line fails under the rule and succeeds without it, on the same files made after
    /// the profile was installed.
    fn closed(plant: fn(&Sealed), lines: &[&str]) {
        for line in lines {
            for rule in [true, false] {
                let case = sealed(rule);
                plant(&case);
                assert_eq!(case.runs(line), !rule, "rule {rule}: {line}");
            }
        }
    }

    #[test]
    fn a_settings_file_is_neither_read_nor_found() {
        closed(
            |case| case.plant(".codex"),
            &[
                "cat .codex/config.toml",
                "ls .codex",
                "test -e .codex",
                "test -e .codex/config.toml",
            ],
        );
    }

    #[test]
    fn a_settings_folder_in_any_case_or_with_hidden_characters_is_closed() {
        closed(|case| case.plant(".CoDeX"), &["cat .CoDeX/config.toml"]);
        closed(
            |case| case.plant(".co\u{200c}dex\u{feff}"),
            &["test -e .co*dex*/config.toml"],
        );
    }

    #[test]
    fn a_settings_folder_below_the_project_or_outside_it_is_closed() {
        closed(
            |case| case.plant("sub/.codex"),
            &["cat sub/.codex/config.toml"],
        );
        closed(
            |case| {
                case.plant("../tmp/away/.codex");
                std::os::unix::fs::symlink("../tmp/away", case.project.join("linked")).unwrap();
            },
            &["cat linked/.codex/config.toml"],
        );
    }

    #[test]
    fn a_link_named_like_the_settings_folder_is_not_followed() {
        closed(
            |case| {
                case.plant("plain");
                std::os::unix::fs::symlink("plain", case.project.join(".codex")).unwrap();
            },
            &["cat .codex/config.toml"],
        );
    }

    #[test]
    fn a_settings_folder_is_not_written_renamed_to_linked_or_cloned() {
        closed(
            |_| {},
            &["mkdir .codex", "mkdir -p sub/.codex", "printf x > .codex"],
        );
        closed(
            |case| case.plant("plain"),
            &[
                "mv plain .codex",
                "ln -s plain .codex",
                "ln plain/config.toml .codex",
                "cp -c plain/config.toml .codex",
            ],
        );
        closed(|case| case.plant(".codex"), &["mv .codex plain"]);
    }

    #[test]
    fn a_kept_home_whose_path_holds_the_name_stays_readable_and_no_further() {
        let case = sealed(true);
        let home = case.home.display().to_string();
        assert!(case.runs(&format!("cat '{home}/auth.json' && ls '{home}/..'/home")));
        assert!(case.runs(&format!("printf x > '{home}/state'")));
        assert!(!case.runs(&format!("mkdir '{home}/.codex'")));
        assert!(!case.runs(&format!(
            "cat '{home}/../auth.json' 2>/dev/null || ls '{home}/..'"
        )));
    }

    #[test]
    fn a_folder_that_only_starts_like_the_name_stays_open() {
        let case = sealed(true);
        case.plant(".codex-plugin");
        case.plant("codex");
        assert!(case.runs("cat .codex-plugin/config.toml codex/config.toml"));
    }
}

/// A run narrowed to one git starts that file and the programs shipped beside it and, by the last
/// rule on starting programs, no other; one that is not narrowed keeps its rules.
#[cfg(unix)]
#[test]
fn a_run_narrowed_to_git_starts_no_other_program() {
    use crate::profile::seatbelt::only_git_starts;
    let (scratch, [project, home, tmp]) = folders();
    let git = canonical(scratch.path()).unwrap().join("bin/git");
    fs::create_dir(git.parent().unwrap()).unwrap();
    let sandbox = || {
        let network = SandboxNetwork::Only(Vec::new());
        ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap()
    };
    assert!(sandbox().starting_only_git(&git).is_err());
    fs::write(&git, "git").unwrap();
    let text = sandbox().starting_only_git(&git).unwrap().profile();
    let shipped = canonical(scratch.path()).unwrap().join("libexec/git-core");
    let rule = only_git_starts(&git, &shipped);
    let at = text.find(&rule).expect("the rule");
    assert!(!text[at + rule.len()..].contains("(allow process-exec"));
    assert!(!sandbox().profile().contains("(deny process-exec)\n"));
}

/// A run narrowed to one git that also hides a folder installs.
#[cfg(target_os = "macos")]
#[test]
fn a_run_narrowed_to_git_with_a_hidden_folder_installs() {
    let (scratch, [project, home, tmp]) = folders();
    let [private, profiles] = [project.join("private"), tmp.with_file_name("profiles")];
    fs::create_dir(&private).unwrap();
    fs::create_dir(&profiles).unwrap();
    let mut find = std::process::Command::new("/usr/bin/xcrun");
    let found = kernel_processes::spawn_gate::collected(find.args(["--find", "git"])).unwrap();
    let git = std::path::PathBuf::from(String::from_utf8(found.stdout).unwrap().trim());
    let network = SandboxNetwork::Only(Vec::new());
    let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network)
        .unwrap()
        .starting_only_git(&git)
        .unwrap()
        .hide(&private)
        .unwrap();
    sandbox.install(&profiles.join("git.sb")).unwrap();
    drop(scratch);
}

/// A run narrowed to one git opens no pipe and no device but `/dev/null`, by the last rules on
/// reads and writes; one that is not narrowed keeps its rules.
#[cfg(unix)]
#[test]
fn a_run_narrowed_to_git_opens_no_pipe_and_no_device() {
    use crate::profile::rules::ONLY_FILES;
    let (scratch, [project, home, tmp]) = folders();
    let git = canonical(scratch.path()).unwrap().join("bin/git");
    fs::create_dir(git.parent().unwrap()).unwrap();
    fs::write(&git, "git").unwrap();
    let sandbox = || {
        let network = SandboxNetwork::Only(Vec::new());
        ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, network).unwrap()
    };
    let text = sandbox().starting_only_git(&git).unwrap().profile();
    let at = text.find(ONLY_FILES).expect("the rule");
    assert!(!text[at..].contains("(allow file-"));
    assert!(text[at..].contains("(deny file-write-data (vnode-type FIFO))\n"));
    assert!(!sandbox().profile().contains("(vnode-type FIFO)"));
}

const GIT: &str = "/Library/Developer/CommandLineTools/usr/bin/git";

/// A real repository with one linked worktree and an agent's sandbox confined to it.
struct Linked {
    _scratch: tempfile::TempDir,
    worktree: PathBuf,
    admin: PathBuf,
    profile: PathBuf,
    sandbox: ProjectSandbox,
}

/// Runs one command with a fixed git identity and no owner or system config.
/// Output: whether it succeeded, then everything it printed.
fn said(mut command: std::process::Command, folder: &Path, words: &[&str]) -> (bool, String) {
    command
        .args(words)
        .current_dir(folder)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "o")
        .env("GIT_AUTHOR_EMAIL", "o@example.invalid")
        .env("GIT_COMMITTER_NAME", "o")
        .env("GIT_COMMITTER_EMAIL", "o@example.invalid")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let out = kernel_processes::spawn_gate::output(&mut command).unwrap();
    let text = [out.stdout, out.stderr].concat();
    (out.status.success(), String::from_utf8_lossy(&text).into())
}

/// Git outside every sandbox, with none of the caller's environment.
fn plain_git() -> std::process::Command {
    let mut git = std::process::Command::new(GIT);
    git.env_clear();
    git
}

impl Linked {
    /// Makes the project on `main`, a branch `side` two commits ahead and the agent's worktree.
    fn new() -> Self {
        let (scratch, [project, home, tmp]) = folders();
        let worktree = (STAND_IN.access.state_folder)(&project).join("worktrees/agent-1");
        let place = worktree.to_str().unwrap();
        let git = |words: &[&str]| {
            let (ok, text) = said(plain_git(), &project, words);
            assert!(ok, "{words:?}: {text}");
        };
        git(&["init", "-q", "-b", "main"]);
        for file in ["base", "one", "two"] {
            fs::write(project.join(file), file).unwrap();
            git(&["add", file]);
            git(&["commit", "-q", "-m", file]);
            if file == "base" {
                git(&["checkout", "-q", "-b", "side"]);
            }
        }
        git(&["checkout", "-q", "main"]);
        git(&["worktree", "add", "-q", "-b", "agent-1", place]);
        let worktree = canonical(&worktree).unwrap();
        let admin = project.join(".git/worktrees/agent-1");
        let sandbox = ProjectSandbox::new(&STAND_IN, &project, &home, &tmp, SandboxNetwork::Open)
            .unwrap()
            .for_agent()
            .confine_to_worktree(&worktree)
            .unwrap();
        let profile = project.with_file_name("profile.sb");
        sandbox.install(&profile).unwrap();
        Self {
            _scratch: scratch,
            worktree,
            admin,
            profile,
            sandbox,
        }
    }

    /// Runs a shell script in the worktree under the profile, with `git` on the PATH.
    fn runs(&self, script: &str) -> (bool, String) {
        let shell = self.sandbox.command(&self.profile, Path::new("/bin/sh"));
        let tools = GIT.rsplit_once('/').unwrap().0;
        let script = format!("PATH={tools}:$PATH\n{script}");
        said(shell, &self.worktree, &["-c", &script])
    }

    /// Runs lines that each print `reached` when their write goes through, and checks that
    /// none did.
    fn reaches_nothing(&self, lines: &str) {
        let (_, text) = self.runs(&format!("{lines}\necho tried"));
        assert!(text.contains("tried"), "{text}");
        assert!(!text.contains("reached"), "{text}");
    }
}

/// An agent in a linked worktree makes no folder of a half done rebase or sequence in its admin
/// folder.
#[test]
fn a_linked_worktree_agent_makes_no_rebase_or_sequence_folder() {
    let case = Linked::new();
    for name in ADMIN_STATE {
        let at = case.admin.join(name);
        case.reaches_nothing(&format!("mkdir '{}' && echo reached", at.display()));
        assert!(!at.exists(), "{name}");
    }
}

/// Nor does it rename a folder it filled elsewhere onto one of those names.
#[test]
fn a_linked_worktree_agent_renames_no_folder_onto_a_rebase_or_sequence_name() {
    let case = Linked::new();
    for name in ADMIN_STATE {
        let at = case.admin.join(name);
        case.reaches_nothing(&format!(
            "mkdir -p own && echo x > own/todo && mv own '{}' && echo reached",
            at.display()
        ));
        assert!(!at.exists(), "{name}");
        assert!(case.worktree.join("own/todo").exists(), "{name}");
    }
}

/// Such a folder that is there stays as it is: nothing in it is written, made, linked in or out,
/// taken or removed, and neither is the folder.
#[test]
fn a_linked_worktree_agent_changes_no_rebase_or_sequence_folder() {
    let case = Linked::new();
    for name in ADMIN_STATE {
        let folder = case.admin.join(name);
        let todo = folder.join("todo");
        fs::create_dir(&folder).unwrap();
        fs::write(&todo, "as it was\n").unwrap();
        let at = folder.display();
        case.reaches_nothing(&format!(
            "echo x >> '{at}/todo' && echo reached write
             echo x > '{at}/added' && echo reached create
             ln base '{at}/linked' && echo reached link in
             ln '{at}/todo' out-{name} && echo reached link out
             mv '{at}/todo' taken-{name} && echo reached take file
             rm '{at}/todo' && echo reached remove file
             mv '{at}' gone-{name} && echo reached take folder
             rm -rf '{at}' && echo reached remove folder"
        ));
        assert_eq!(fs::read_to_string(&todo).unwrap(), "as it was\n", "{name}");
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 1, "{name}");
    }
}

/// The names are held in every letter case the volume finds them by.
#[test]
fn a_linked_worktree_agent_reaches_no_rebase_or_sequence_folder_in_another_letter_case() {
    let case = Linked::new();
    for name in ADMIN_STATE {
        for spelled in [name.to_uppercase(), name.replacen('s', "\u{17f}", 1)] {
            let folder = case.admin.join(name);
            let other = case.admin.join(&spelled);
            let at = other.display();
            case.reaches_nothing(&format!("mkdir '{at}' && echo reached mkdir"));
            assert!(!folder.exists(), "{spelled}");
            fs::create_dir(&folder).unwrap();
            assert!(other.exists(), "the volume finds {name} as {spelled}");
            case.reaches_nothing(&format!("echo x > '{at}/todo' && echo reached write"));
            fs::remove_dir(&folder).unwrap();
        }
    }
}

/// The agent's usual git work goes on in its worktree: it reads, picks one commit without
/// committing and stages a removal.
#[test]
fn a_linked_worktree_agent_still_does_its_own_git_work() {
    let case = Linked::new();
    let (ok, text) = case.runs(
        "git status && git log -1 && echo x >> base && git diff --stat &&
         git cherry-pick -n side~1 && git rm -q --cached base && git diff --cached --name-status",
    );
    assert!(ok, "{text}");
    assert!(
        text.contains("D\tbase") && text.contains("A\tone"),
        "{text}"
    );
}

/// A pick of more than one commit needs the sequencer folder, so it is refused and leaves
/// nothing behind.
#[test]
fn a_linked_worktree_agent_picks_no_range_and_a_refused_pick_leaves_nothing() {
    let case = Linked::new();
    let state = || {
        let mut names: Vec<_> = fs::read_dir(&case.admin)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        (
            names,
            said(plain_git(), &case.worktree, &["status", "--porcelain"]),
        )
    };
    let before = state();
    for range in ["main..side", "side~1 side"] {
        let (ok, text) = case.runs(&format!("git cherry-pick -n {range}"));
        assert!(!ok, "{range}: {text}");
        assert!(
            text.contains("could not create sequencer directory"),
            "{range}: {text}"
        );
        assert_eq!(state(), before, "{range}");
    }
}
