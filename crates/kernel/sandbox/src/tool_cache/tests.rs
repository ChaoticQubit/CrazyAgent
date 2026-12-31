use super::*;
use crate::poll_support::poll_until;
use std::process::Command;

#[test]
fn a_folder_name_from_uv_is_lowercase_letters_digits_and_dashes_only() {
    for name in ["sdists-v10", "wheels-v6", "a", &"a".repeat(64)] {
        assert!(plain_name(name), "{name}");
    }
    for name in [
        "",
        ".git",
        ".GIT",
        ".Git",
        "..",
        ".",
        "Upper",
        "a/b",
        "a.b",
        "a b",
        &"a".repeat(65),
    ] {
        assert!(!plain_name(name), "{name}");
    }
}

/// No two level and shape pairs share a cache, Full access gets none, and under One per agent each
/// agent gets its own, apart from every shared one. What a run is given sets each of them apart.
#[test]
fn shared_caches_differ_by_level_and_shape_and_full_access_gets_none() {
    let mut keys = std::collections::BTreeSet::new();
    for access in [AgentAccess::Sandboxed, AgentAccess::OwnBranch] {
        for shape in CacheShape::ALL {
            for given in ["", "a server", "a key"] {
                let shared = key(ToolCacheScope::Shared, access, shape, "35", given);
                assert!(keys.insert(shared.unwrap()));
            }
        }
        for agent in ["35", "52", "master"] {
            let own = key(
                ToolCacheScope::PerAgent,
                access,
                CacheShape::Worktree,
                agent,
                "",
            )
            .unwrap();
            let clone = CacheShape::Clone;
            let scope = ToolCacheScope::PerAgent;
            assert_eq!(own, key(scope, access, clone, agent, "").unwrap());
            keys.insert(own);
            keys.insert(key(scope, access, clone, agent, "a server").unwrap());
        }
    }
    assert_eq!(keys.len(), 2 * 3 * CacheShape::ALL.len() + 12);
    for start in ["sandboxed-worktree-", "own-branch-clone-"] {
        assert_eq!(keys.iter().filter(|key| key.starts_with(start)).count(), 3);
    }
    for scope in [ToolCacheScope::Shared, ToolCacheScope::PerAgent] {
        assert_eq!(
            key(scope, AgentAccess::Full, CacheShape::ProjectRoot, "35", ""),
            None
        );
    }
}

/// A bucket named `.git` or over 64 bytes, or a 17th bucket, refuses the whole fresh cache, and up
/// to 16 plain buckets pass.
#[test]
fn a_bucket_name_or_count_out_of_bounds_refuses_the_cache() {
    let mark = |cache: &Path, name: &str| {
        std::fs::create_dir_all(cache.join(name)).unwrap();
        std::fs::write(cache.join(name).join(MARKER), "").unwrap();
    };
    for name in [".git", ".GIT", &"a".repeat(65), "Upper", "a.b"] {
        let temp = tempfile::tempdir().unwrap();
        mark(temp.path(), "sdists-v10");
        mark(temp.path(), name);
        assert_eq!(
            buckets_in(temp.path()),
            Err("tool_cache_bucket_refused"),
            "{name}"
        );
    }
    let temp = tempfile::tempdir().unwrap();
    for index in 0..BUCKETS_MAX {
        mark(temp.path(), &format!("bucket-{index}"));
    }
    std::fs::create_dir(temp.path().join("unmarked")).unwrap();
    std::fs::write(temp.path().join("CACHEDIR.TAG"), "tag").unwrap();
    assert_eq!(buckets_in(temp.path()).unwrap().len(), BUCKETS_MAX);
    mark(temp.path(), "bucket-16");
    assert_eq!(buckets_in(temp.path()), Err("tool_cache_bucket_refused"));
}

/// A stand-in by-handle removal: empties the folder `name` of `parent` through handles,
/// never following a link, then removes it; an entry that is no folder, a link included,
/// is unlinked from `parent` as it is. Inputs: the open parent, the entry name and the
/// refusal code. Output: done, or the code.
fn removed(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &str,
    otherwise: &'static str,
) -> Result<(), &'static str> {
    let found =
        rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW).map_err(|_| otherwise)?;
    if FileType::from_raw_mode(found.st_mode) != FileType::Directory {
        return rustix::fs::unlinkat(parent, name, AtFlags::empty()).map_err(|_| otherwise);
    }
    let folder =
        rustix::fs::openat(parent, name, OPEN_FOLDER, Mode::empty()).map_err(|_| otherwise)?;
    let names: Vec<String> = rustix::fs::Dir::read_from(&folder)
        .map_err(|_| otherwise)?
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|entry| entry != "." && entry != "..")
        .collect();
    for entry in &names {
        removed(folder.as_fd(), entry, otherwise)?;
    }
    rustix::fs::unlinkat(parent, name, AtFlags::REMOVEDIR).map_err(|_| otherwise)
}

/// Opens a fresh folder the way `prepare` opens a project's folder. Output: the guard and
/// the open folder.
fn record_folder() -> (tempfile::TempDir, OwnedFd) {
    let folder = tempfile::tempdir().unwrap();
    let owned = rustix::fs::open(folder.path(), OPEN_FOLDER, Mode::empty()).unwrap();
    (folder, owned)
}

/// The names in a folder, sorted. Input: the folder. Output: the names.
fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort_unstable();
    names
}

/// A launch still writing through a staging file it opened cannot change the record another
/// launch published, since each writer stages in a file of its own.
#[test]
fn a_writer_still_holding_its_staging_file_cannot_change_the_record() {
    let (folder, owned) = record_folder();
    let mut held = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(folder.path().join("k.primed.new"))
        .unwrap();
    write_record(&owned, "k.primed", "id 1", &["abc".to_owned()]).unwrap();
    held.write_all(b"zz\n").unwrap();
    assert_eq!(
        read_record(&owned, "k.primed"),
        Some(("id 1".to_owned(), vec!["abc".to_owned()]))
    );
}

/// Writing a record twice leaves only the record, holding the last write.
#[test]
fn a_written_record_leaves_no_staging_file() {
    let (folder, owned) = record_folder();
    write_record(&owned, "k.primed", "id 1", &["abc".to_owned()]).unwrap();
    write_record(&owned, "k.primed", "id 2", &["def".to_owned()]).unwrap();
    assert_eq!(names_in(folder.path()), ["k.primed"]);
    assert_eq!(
        read_record(&owned, "k.primed"),
        Some(("id 2".to_owned(), vec!["def".to_owned()]))
    );
}

/// A staging file left by a dead process that had this pid is removed once, the record is
/// written, and no staging file is left.
#[test]
fn a_staging_file_left_under_this_name_is_replaced() {
    let (folder, owned) = record_folder();
    std::fs::write(folder.path().join("k.primed.1.0.new"), b"left").unwrap();
    publish(&owned, "k.primed", "k.primed.1.0.new", b"id 1\nabc\n").unwrap();
    assert_eq!(names_in(folder.path()), ["k.primed"]);
    assert_eq!(
        read_record(&owned, "k.primed"),
        Some(("id 1".to_owned(), vec!["abc".to_owned()]))
    );
}

/// A record write removes the staging files of this record that another process left, and
/// keeps this process's own and every name that is not exactly a staging name of the record.
#[test]
fn a_record_write_sweeps_staging_files_another_process_left() {
    let (folder, owned) = record_folder();
    let own = std::process::id();
    let other = own.wrapping_add(1);
    assert_ne!(other, own);
    let own_side = format!("k.primed.{own}.999999999.new");
    let kept = [
        own_side.as_str(),
        "k.primed.x.0.new",
        "k.primed..0.new",
        "k.primed.1.new",
        "k.primed.1.0.new.bak",
        "other.primed.1.0.new",
    ];
    for name in kept {
        std::fs::write(folder.path().join(name), b"kept").unwrap();
    }
    std::fs::write(
        folder.path().join(format!("k.primed.{other}.0.new")),
        b"left",
    )
    .unwrap();
    write_record(&owned, "k.primed", "id 1", &["abc".to_owned()]).unwrap();
    let mut expected: Vec<String> = kept.iter().map(|name| (*name).to_owned()).collect();
    expected.push("k.primed".to_owned());
    expected.sort_unstable();
    assert_eq!(names_in(folder.path()), expected);
    assert_eq!(
        read_record(&owned, "k.primed"),
        Some(("id 1".to_owned(), vec!["abc".to_owned()]))
    );
}

std::thread_local! {
    /// The names the priming rows' removal stand-ins were asked for, on this row's thread.
    static ASKED: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A removal stand-in that notes each name it is asked for, then removes it as
/// [`removed`] does. Inputs and output: as [`removed`].
fn noted(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &str,
    otherwise: &'static str,
) -> Result<(), &'static str> {
    ASKED.with(|asked| asked.borrow_mut().push(name.to_owned()));
    removed(parent, name, otherwise)
}

/// A removal stand-in that notes each name it is asked for and refuses every one, as a
/// folder too deep or still gaining entries is refused. Inputs: as [`removed`]. Output: the
/// refusal.
fn noted_and_kept(
    _parent: std::os::fd::BorrowedFd<'_>,
    name: &str,
    _otherwise: &'static str,
) -> Result<(), &'static str> {
    ASKED.with(|asked| asked.borrow_mut().push(name.to_owned()));
    Err("kept by the stand-in")
}

/// A removal stand-in that notes each name it is asked for, removes this process's own
/// priming folder as [`removed`] does and refuses any other. Inputs: as [`removed`].
/// Output: done for its own folder, else the refusal.
fn noted_and_kept_unless_own(
    parent: std::os::fd::BorrowedFd<'_>,
    name: &str,
    otherwise: &'static str,
) -> Result<(), &'static str> {
    ASKED.with(|asked| asked.borrow_mut().push(name.to_owned()));
    if name.starts_with(&format!(".priming-{}-", std::process::id())) {
        removed(parent, name, otherwise)
    } else {
        Err("kept by the stand-in")
    }
}

/// A priming command that fails. Inputs: the priming folder and uv. Output: the command.
fn priming_fails(_folder: &Path, _uv: &Path) -> Command {
    Command::new("/usr/bin/false")
}

/// A priming command that ends well with an empty cache, so no bucket is found. Inputs: the
/// priming folder and uv. Output: the command.
fn priming_empty(folder: &Path, _uv: &Path) -> Command {
    let mut command = Command::new("/bin/mkdir");
    command.arg(folder.join("cache"));
    command
}

/// The hooks the priming rows use: the given removal and priming command. Inputs: the two.
/// Output: the hooks.
fn priming_hooks(
    remove_agent_entry: fn(
        std::os::fd::BorrowedFd<'_>,
        &str,
        &'static str,
    ) -> Result<(), &'static str>,
    priming_command: fn(&Path, &Path) -> Command,
) -> ToolCacheHooks {
    fn unpin(_parent: std::os::fd::BorrowedFd<'_>, _name: &str) {}
    ToolCacheHooks {
        unpin,
        remove_agent_entry,
        priming_command,
    }
}

/// A priming first removes, through the hooks, each priming folder another process left,
/// and keeps this process's own and every name that is not exactly a priming folder's.
#[test]
fn a_priming_sweeps_the_priming_folders_another_process_left() {
    let (folder, tools) = record_folder();
    let own = std::process::id();
    let other = own.wrapping_add(1);
    assert_ne!(other, own);
    let left = format!(".priming-{other}-1");
    std::fs::create_dir_all(folder.path().join(&left).join("home")).unwrap();
    std::fs::write(folder.path().join(&left).join("home").join("x"), b"x").unwrap();
    let own_folder = format!(".priming-{own}-2");
    let kept = [
        own_folder.as_str(),
        ".priming-x-1",
        ".priming-1",
        ".priming-1-1-1",
        "priming-1-1",
        "0123456789abcdef0123456789abcdef",
    ];
    for name in kept {
        std::fs::create_dir(folder.path().join(name)).unwrap();
    }
    let hooks = priming_hooks(noted, priming_fails);
    let primed = prime(
        &hooks,
        &tools,
        folder.path(),
        Path::new("/usr/bin/true"),
        &|| false,
    );
    assert_eq!(primed, Err("tool_cache_priming_failed"));
    let mut expected: Vec<String> = kept.iter().map(|name| (*name).to_owned()).collect();
    expected.sort_unstable();
    assert_eq!(names_in(folder.path()), expected);
    assert!(ASKED.with(|asked| asked.borrow().contains(&left)));
}

/// A priming folder another process left that the removal refuses stays, and the priming
/// goes on and finds its buckets.
#[test]
fn a_priming_goes_on_when_a_left_folder_cannot_be_removed() {
    let (folder, tools) = record_folder();
    let left = format!(".priming-{}-1", std::process::id().wrapping_add(1));
    std::fs::create_dir(folder.path().join(&left)).unwrap();
    let hooks = priming_hooks(noted_and_kept_unless_own, priming_empty);
    let primed = prime(
        &hooks,
        &tools,
        folder.path(),
        Path::new("/usr/bin/true"),
        &|| false,
    );
    assert!(ASKED.with(|asked| asked.borrow().contains(&left)));
    assert_eq!(names_in(folder.path()), [left]);
    assert_eq!(primed, Ok(Vec::new()));
}

/// A priming removes its own folder through the hooks: the folder is gone once the removal
/// takes it, and a removal that refuses fails the priming with its plain code.
#[test]
fn a_priming_removes_its_own_folder_through_the_hooks() {
    let (folder, tools) = record_folder();
    let hooks = priming_hooks(noted, priming_empty);
    let primed = prime(
        &hooks,
        &tools,
        folder.path(),
        Path::new("/usr/bin/true"),
        &|| false,
    );
    assert_eq!(primed, Ok(Vec::new()));
    assert_eq!(names_in(folder.path()), Vec::<String>::new());
    let own = format!(".priming-{}-", std::process::id());
    let asked = ASKED.with(|asked| asked.borrow().clone());
    assert_eq!(asked.len(), 1);
    assert!(asked[0].starts_with(&own));
    let (folder, tools) = record_folder();
    let hooks = priming_hooks(noted_and_kept, priming_empty);
    let primed = prime(
        &hooks,
        &tools,
        folder.path(),
        Path::new("/usr/bin/true"),
        &|| false,
    );
    assert_eq!(primed, Err("tool_cache_priming_failed"));
}

/// A rename that fails removes the writer's staging file and refuses the record.
#[test]
fn a_failed_rename_removes_the_staging_file() {
    let (folder, owned) = record_folder();
    std::fs::create_dir(folder.path().join("k.primed")).unwrap();
    std::fs::write(folder.path().join("k.primed").join("inside"), b"x").unwrap();
    assert_eq!(
        publish(&owned, "k.primed", "k.primed.1.0.new", b"id 1\n"),
        Err("tool_cache_record_unwritten")
    );
    assert_eq!(names_in(folder.path()), ["k.primed"]);
}

/// A priming command that counts its runs beside the tool cache folder and ends once a
/// `go` file is there. Inputs: the priming folder and uv. Output: the command.
fn priming_held(folder: &Path, _uv: &Path) -> Command {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg(
            "echo run >> \"$1/../../runs\"; \
             while [ ! -e \"$1/../../go\" ]; do /bin/sleep 0.02; done; /bin/mkdir \"$1/cache\"",
        )
        .arg("priming")
        .arg(folder);
    command
}

/// Waits, at most a minute, for a file. Input: the file.
fn appears(file: &Path) {
    let until = Instant::now() + Duration::from_secs(60);
    assert!(poll_until(until, || file.exists()), "{file:?}");
}

/// Two warmings at once run uv once, and a later one finds its record.
#[test]
fn warmings_at_once_prime_uv_once() {
    let runtime = tempfile::tempdir().unwrap();
    let hooks = priming_hooks(noted, priming_held);
    let uv = Path::new("/usr/bin/true");
    std::thread::scope(|scope| {
        let both = [(); 2].map(|()| scope.spawn(|| warm(&hooks, runtime.path(), uv, &|| false)));
        appears(&runtime.path().join("runs"));
        std::fs::write(runtime.path().join("go"), "").unwrap();
        for one in both {
            assert_eq!(one.join().unwrap(), Ok(()));
        }
    });
    assert_eq!(warm(&hooks, runtime.path(), uv, &|| false), Ok(()));
    let runs = std::fs::read_to_string(runtime.path().join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 1);
}

/// A caller that gives up ends the priming and leaves no record and no priming folder.
#[test]
fn a_caller_that_gives_up_ends_the_priming() {
    let runtime = tempfile::tempdir().unwrap();
    let hooks = priming_hooks(noted, priming_held);
    let uv = Path::new("/usr/bin/true");
    let runs = runtime.path().join("runs");
    let asked = Instant::now();
    assert_eq!(
        warm(&hooks, runtime.path(), uv, &|| runs.exists()),
        Err("tool_cache_priming_failed")
    );
    assert!(asked.elapsed() < PRIMING_TIME);
    assert_eq!(names_in(&runtime.path().join(FOLDER)), Vec::<String>::new());
}

/// A runtime folder holding one project's caches of the given names, each with a file inside.
fn cached(runtime: &Path, project: &str, names: &[&str]) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let owned = project_folder(runtime, project);
    std::fs::create_dir_all(&owned).unwrap();
    for name in names {
        std::fs::create_dir_all(owned.join(name).join("uv")).unwrap();
        std::fs::write(owned.join(name).join("uv/kept"), "x").unwrap();
    }
    for folder in [runtime.join(FOLDER), owned.clone()] {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    owned
}

fn own(agent: &str) -> String {
    own_name(AgentAccess::Sandboxed, agent)
}

fn given(agent: &str, given: &str) -> String {
    let scope = ToolCacheScope::PerAgent;
    let access = AgentAccess::Sandboxed;
    key(scope, access, CacheShape::Worktree, agent, given).unwrap()
}

/// Setting an agent's caches aside moves only its own, a shut one included, and follows no link;
/// the sweep then deletes them and keeps what a link named.
#[test]
fn an_agents_caches_are_set_aside_and_then_deleted_without_following_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let runtime = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("decoy"), "x").unwrap();
    let [mine, theirs, writes] = [own("mine"), own("theirs"), own("mine+writes")];
    let served = given("mine", "a server");
    let beside = format!("{served}-2");
    let served_theirs = given("theirs", "a server");
    let owned = cached(
        runtime.path(),
        "project",
        &[
            &mine,
            &served,
            &beside,
            &theirs,
            &served_theirs,
            "sandboxed-root",
        ],
    );
    std::os::unix::fs::symlink(outside.path(), owned.join(&writes)).unwrap();
    std::os::unix::fs::symlink(outside.path(), owned.join(&mine).join("out")).unwrap();
    std::fs::set_permissions(owned.join(&mine), std::fs::Permissions::from_mode(0o0)).unwrap();

    let agents = ["mine", "mine+writes"];
    assert_eq!(set_aside_agents(runtime.path(), "project", &agents), Ok(()));
    let mut left = names_in(&owned);
    left.sort();
    let mut expected = vec![theirs, served_theirs, "sandboxed-root".to_owned()];
    expected.sort();
    assert_eq!(left, expected);

    let hooks = priming_hooks(removed, priming_fails);
    assert_eq!(sweep_removed(&hooks, runtime.path()), Ok(()));
    let tools = names_in(&runtime.path().join(FOLDER));
    assert_eq!(tools.len(), 1, "{tools:?}");
    assert!(outside.path().join("decoy").is_file());
}

/// A folder in the tool cache folder that the host gave no such name stays.
#[test]
fn a_sweep_deletes_only_what_has_the_name_of_a_cache_set_aside() {
    let runtime = tempfile::tempdir().unwrap();
    cached(runtime.path(), "project", &[]);
    let tools = runtime.path().join(FOLDER);
    let others = [
        ".removed-notes",
        ".removed-1-1",
        ".removed-1-1-x",
        ".removed-1-1-1-1",
    ];
    for name in others.into_iter().chain([".removed-1-1-1"]) {
        std::fs::create_dir(tools.join(name)).unwrap();
    }
    let hooks = priming_hooks(removed, priming_fails);
    assert_eq!(sweep_removed(&hooks, runtime.path()), Ok(()));
    assert!(!tools.join(".removed-1-1-1").exists());
    for name in others {
        assert!(tools.join(name).is_dir(), "{name}");
    }
}

/// Only the caches of a project that is not kept are set aside.
#[test]
fn an_unlisted_projects_caches_are_set_aside() {
    let runtime = tempfile::tempdir().unwrap();
    let kept = cached(runtime.path(), "kept", &["sandboxed-root"]);
    let gone = cached(runtime.path(), "gone", &["sandboxed-root"]);
    std::fs::write(runtime.path().join(FOLDER).join(RECORD), "id\n").unwrap();
    assert_eq!(
        set_aside_projects(runtime.path(), &["kept".to_owned()]),
        Ok(())
    );
    assert!(kept.is_dir() && !gone.exists());
    assert!(runtime.path().join(FOLDER).join(RECORD).is_file());
}

/// What a removal refused is reported once and left alone by the sweeps after it, which still
/// delete what is set aside later.
#[test]
fn a_cache_that_cannot_be_removed_is_tried_and_reported_once() {
    let runtime = tempfile::tempdir().unwrap();
    let set_aside = || {
        cached(runtime.path(), "project", &[&own("mine")]);
        assert_eq!(
            set_aside_agents(runtime.path(), "project", &["mine"]),
            Ok(())
        );
    };
    let asked = || ASKED.with(|asked| asked.borrow().len());
    set_aside();
    let refusing = priming_hooks(noted_and_kept, priming_fails);
    assert_eq!(
        sweep_removed(&refusing, runtime.path()),
        Err("kept by the stand-in")
    );
    assert_eq!(sweep_removed(&refusing, runtime.path()), Ok(()));
    assert_eq!(asked(), 1);
    set_aside();
    let hooks = priming_hooks(noted, priming_fails);
    assert_eq!(sweep_removed(&hooks, runtime.path()), Ok(()));
    assert_eq!(asked(), 2);
    assert_eq!(names_in(&runtime.path().join(FOLDER)).len(), 2);
}

/// A link in place of a folder above the caches, to one outside holding a cache of the same
/// name, moves nothing there.
#[test]
fn a_linked_folder_above_the_caches_moves_nothing_through_it() {
    for linked_project in [false, true] {
        let runtime = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let owned = cached(outside.path(), "project", &[&own("mine")]);
        let tools = runtime.path().join(FOLDER);
        if linked_project {
            cached(runtime.path(), "other", &[]);
            std::fs::create_dir_all(&tools).unwrap();
            std::os::unix::fs::symlink(&owned, tools.join(owned.file_name().unwrap())).unwrap();
        } else {
            std::os::unix::fs::symlink(outside.path().join(FOLDER), &tools).unwrap();
        }
        assert!(set_aside_agents(runtime.path(), "project", &["mine"]).is_err());
        assert!(owned.join(own("mine")).is_dir(), "{linked_project}");
    }
}

/// Sets or clears the immutable flag an agent may put on its own file.
#[cfg(target_os = "macos")]
fn flagged(file: &Path, flag: &str) {
    let mut command = Command::new("/usr/bin/chflags");
    command.args([flag.as_ref(), file.as_os_str()]);
    let mut child = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    assert!(child.wait().unwrap().success());
}

/// A file pinned where a cache folder belongs leaves that cache alone: every later launch is
/// given the same fresh one beside it, which goes with the agent's caches.
#[cfg(target_os = "macos")]
#[test]
fn a_pinned_file_in_the_way_gives_a_fresh_cache_beside_it() {
    let runtime = tempfile::tempdir().unwrap();
    let hooks = priming_hooks(removed, priming_fails);
    let key = own("mine");
    let prepared = || prepare(&hooks, runtime.path(), "project", &key, None);
    let first = prepared().unwrap().root;
    std::fs::remove_dir(first.join(PNPM)).unwrap();
    std::fs::write(first.join(PNPM), "x").unwrap();
    flagged(&first.join(PNPM), "uchg");

    let fresh = prepared().map(|prepared| prepared.root);
    let again = prepared().map(|prepared| prepared.root);
    flagged(&first.join(PNPM), "nouchg");

    let beside = first.with_file_name(format!("{key}-2"));
    assert_eq!(fresh, Ok(beside.clone()));
    assert_eq!(again, Ok(beside.clone()));
    assert!(beside.join(PNPM).is_dir() && first.join(PNPM).is_file());
    assert_eq!(
        set_aside_agents(runtime.path(), "project", &["mine"]),
        Ok(())
    );
    assert!(!first.exists() && !beside.exists());
}

/// What pnpm does to install from its store: it locks the store in a private folder of
/// `XDG_RUNTIME_DIR`, or of the folder every program shares when that is not set, writes the
/// package's metadata and files, and clones and links them into the project.
#[cfg(target_os = "macos")]
const INSTALLS: &str = r#"set -e
locks="${XDG_RUNTIME_DIR:-$1}/pnpm-store-operation-locks"
mkdir -p -m 700 "$locks"
/usr/bin/perl -MFcntl=:flock -e 'open(my $l, ">>", $ARGV[0]) or exit 1; flock($l, LOCK_EX | LOCK_NB) or exit 2' "$locks/all-stores.lock"
mkdir -p "$pnpm_config_store_dir/files" "$pnpm_config_cache_dir/metadata"
echo x > "$pnpm_config_store_dir/files/a"
echo x > "$pnpm_config_cache_dir/metadata/a"
cp -c "$pnpm_config_store_dir/files/a" cloned
ln "$pnpm_config_store_dir/files/a" linked"#;

#[cfg(target_os = "macos")]
struct Agent {
    folder: PathBuf,
    sandbox: crate::profile::ProjectSandbox,
}

#[cfg(target_os = "macos")]
impl Agent {
    /// An agent with folders of its own below `root`, given a cache when it has one.
    fn at(root: &Path, name: &str, cache: Option<&Path>) -> Self {
        let folder = root.join(name);
        let [project, home, tmp] = ["project", "home", "tmp"].map(|part| folder.join(part));
        for made in [&project, &home, &tmp] {
            std::fs::create_dir_all(made).unwrap();
        }
        let hooks = &crate::test_hooks::STAND_IN;
        let network = crate::net::SandboxNetwork::Open;
        let sandbox =
            crate::profile::ProjectSandbox::new(hooks, &project, &home, &tmp, network).unwrap();
        let sandbox = match cache {
            Some(cache) => sandbox.allow_tool_cache(cache, false).unwrap(),
            None => sandbox,
        };
        Self { folder, sandbox }
    }

    fn command(&self, program: &str) -> Command {
        let profile = self.folder.join("agent.sb");
        self.sandbox.install(&profile).unwrap();
        self.sandbox.command(&profile, Path::new(program))
    }

    fn runs(&self, script: &str, argument: &Path) -> std::process::Output {
        let mut command = self.command("/bin/sh");
        command.args(["-c", script, "row"]).arg(argument);
        kernel_processes::spawn_gate::collected(&mut command).unwrap()
    }

    fn variable(&self, name: &str) -> Option<PathBuf> {
        let command = self.command("/usr/bin/true");
        let mut held = command.get_envs().filter(|(known, _)| *known == name);
        held.next()?.1.map(PathBuf::from)
    }
}

/// Agents of one cache install from its store and lock it in the same place, with nothing
/// written in the folder every program shares.
#[cfg(target_os = "macos")]
#[test]
fn an_agent_installs_from_the_store_it_is_given() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = tempfile::tempdir().unwrap();
    let root = crate::paths::canonical(scratch.path()).unwrap();
    let hooks = priming_hooks(removed, priming_fails);
    let prepared = || prepare(&hooks, &root, "project", "sandboxed-worktree", None);
    let shared = root.join("shared");
    std::fs::create_dir(&shared).unwrap();

    let cache = prepared().unwrap().root;
    let agents = ["one", "two"].map(|name| Agent::at(&root, name, Some(&cache)));
    for agent in &agents {
        let done = agent.runs(INSTALLS, &shared);
        assert!(done.status.success(), "{done:?}");
    }
    assert_eq!(names_in(&shared), Vec::<String>::new());
    let locks = agents[0].variable("XDG_RUNTIME_DIR").expect("a folder");
    assert_eq!(agents[1].variable("XDG_RUNTIME_DIR"), Some(locks.clone()));

    std::fs::set_permissions(&locks, std::fs::Permissions::from_mode(0o777)).unwrap();
    prepared().unwrap();
    let mode = std::fs::metadata(&locks).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700, "pnpm locks only in a private folder");
}

/// The owner's store and locks, and another agent's cache and home, take no write, no lock and
/// no link from an agent that installs from its own store.
#[cfg(target_os = "macos")]
#[test]
fn an_agents_store_opens_no_other_store() {
    let scratch = tempfile::tempdir().unwrap();
    let root = crate::paths::canonical(scratch.path()).unwrap();
    let hooks = priming_hooks(removed, priming_fails);
    let [mine, theirs] = ["mine", "theirs"].map(|agent| {
        let cache = prepare(&hooks, &root, "project", &own(agent), None).unwrap();
        Agent::at(&root, agent, Some(&cache.root))
    });
    let held = |name: &str| theirs.variable(name).expect("a folder");
    let kept_out = [
        root.join("owner/Library/pnpm/store"),
        root.join("owner/pnpm-store-operation-locks"),
        held("pnpm_config_store_dir"),
        held("pnpm_config_cache_dir"),
        held("XDG_RUNTIME_DIR"),
    ];
    let tries = [
        "echo y > \"$1/kept\"",
        "echo y > \"$1/new\"",
        "ln \"$1/kept\" linked",
        "/usr/bin/perl -MFcntl=:flock -e 'open(my $l, \"<\", $ARGV[0]) or exit 1; flock($l, LOCK_EX) or exit 2' \"$1/kept\"",
    ];
    for folder in &kept_out {
        std::fs::create_dir_all(folder).unwrap();
        std::fs::write(folder.join("kept"), "x").unwrap();
        for script in tries {
            let done = mine.runs(script, folder);
            assert!(!done.status.success(), "{script} in {folder:?}");
        }
        assert_eq!(names_in(folder), ["kept"], "{folder:?}");
        assert_eq!(std::fs::read(folder.join("kept")).unwrap(), b"x");
    }
}

/// Without a tool cache, as at Full access, pnpm's store and metadata both lie in the `.cache`
/// that is carried from run to run; with one only the metadata does.
#[cfg(target_os = "macos")]
#[test]
fn what_pnpm_needs_offline_lies_in_folders_that_are_kept() {
    let scratch = tempfile::tempdir().unwrap();
    let root = crate::paths::canonical(scratch.path()).unwrap();
    let hooks = priming_hooks(removed, priming_fails);
    let cache = prepare(&hooks, &root, "project", &own("one"), None).unwrap();
    for (name, granted) in [("one", Some(cache.root.as_path())), ("two", None)] {
        let agent = Agent::at(&root, name, granted);
        let carried = agent.folder.join("home/.cache");
        let metadata = agent.variable("pnpm_config_cache_dir").expect("a folder");
        assert!(metadata.starts_with(&carried), "{metadata:?}");
        let store = agent.variable("pnpm_config_store_dir").expect("a folder");
        assert!(store.starts_with(granted.unwrap_or(&carried)), "{store:?}");
    }
}

/// Files pnpm installs share no file with the store, with a tool cache or without, in a sandbox
/// or at Full access, whatever a harness asks for.
#[cfg(target_os = "macos")]
#[test]
fn pnpm_installs_no_hard_link_to_the_store_it_is_given() {
    let scratch = tempfile::tempdir().unwrap();
    let root = crate::paths::canonical(scratch.path()).unwrap();
    let hooks = priming_hooks(removed, priming_fails);
    let cache = prepare(&hooks, &root, "project", &own("one"), None).unwrap();
    let method = "pnpm_config_package_import_method";
    for (name, granted) in [("one", Some(cache.root.as_path())), ("two", None)] {
        let agent = Agent::at(&root, name, granted);
        let mut harness = Command::new("/usr/bin/true");
        harness.current_dir(agent.folder.join("project"));
        harness.env(method, "hardlink");
        let profile = agent.folder.join("agent.sb");
        agent.sandbox.install(&profile).unwrap();
        let confined = agent.sandbox.wrap(&profile, &harness).unwrap();
        let full_access = agent.sandbox.wrap_unconfined(&harness).unwrap();
        for command in [agent.command("/usr/bin/true"), confined, full_access] {
            let held: Vec<_> = command
                .get_envs()
                .filter(|(known, _)| *known == method)
                .collect();
            let wanted = std::ffi::OsStr::new("clone-or-copy");
            assert_eq!(held, [(method.as_ref(), Some(wanted))], "{name}");
        }
    }
}
