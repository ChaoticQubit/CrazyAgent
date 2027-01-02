//! Guards of two agents one below the other, and lists and records other helpers left.
use super::disk::{AGENTS, FULL, entry, list, parts, passed, rights, snapshots};
use super::{GROUP, READ};
use crate::back::{Reach, Root, walks};
use crate::dacl::{
    ALL_APPLICATION_PACKAGES, converge, entries, package, reads_tree, specific, without,
};
use crate::grants;
use crate::handed::{beyond, handed, renewed};
use crate::plan::{Access, Ace, MODIFY, plan, same, within};
use crate::profile::{BoundaryProfile, Capability, Guard, Guarded};
use crate::snapshot::{self, Gone, guard};

const TOP: &str = r"C:\mira\shop";
const OUTER: &str = r"C:\mira\shop\a";
const INNER: &str = r"C:\mira\shop\a\b";
const LAST: &str = r"C:\mira\shop\a\b\c";
const ALL: [&str; 4] = [TOP, OUTER, INNER, LAST];
const R: &[u8] = &AGENTS[0];
const Q: &[u8] = &AGENTS[1];

/// Four folders one in the other, each with its list and whether it takes nothing from above.
#[derive(Clone)]
struct Folders([(Vec<u8>, bool); 4]);

impl Folders {
    fn with(own: &[Vec<u8>]) -> Self {
        let top = list(own);
        let outer = passed(&top);
        let inner = passed(&outer);
        let last = passed(&inner);
        Self([top, outer, inner, last].map(|list| (list, false)))
    }

    fn list(&self, path: &str) -> &[u8] {
        &self.0[at(path)].0
    }

    fn has(&self, path: &str, sid: &[u8]) -> u32 {
        rights(self.list(path), sid)
    }

    fn guard(&mut self, path: &str, sid: &[u8], access: Access) {
        let wanted = converge(self.list(path), sid, access, true).unwrap();
        let (list, cut) = &mut self.0[at(path)];
        *list = wanted.unwrap_or_else(|| list.clone());
        *cut = true;
        self.hand_on(path);
    }

    /// What is below a folder follows it, but for a folder that takes nothing from above and all in it.
    fn hand_on(&mut self, top: &str) {
        for below in at(top) + 1..4 {
            if self.0[below].1 {
                return;
            }
            let from = passed(&self.0[below - 1].0);
            if let Some(list) = renewed(&self.0[below].0, &from, true).unwrap() {
                self.0[below].0 = list;
            }
        }
    }

    fn clear(&mut self, root: &Root<'_>, sid: &[u8]) {
        let reach = Reach {
            container: sid,
            wrote: root.wrote,
            own: false,
        };
        for (list, _) in &mut self.0[at(root.path)..] {
            if let Some(less) = reach.without(list, 1).unwrap() {
                *list = less;
            }
        }
    }

    /// Whether the look at a folder below one an agent is shut out of finds that it lets the agent do more.
    fn lets_more(&self, path: &str, guarded: &str, sid: &[u8]) -> bool {
        beyond(self.list(path), &passed(self.list(guarded)), sid, true).unwrap()
    }
}

fn at(path: &str) -> usize {
    ALL.iter().position(|one| *one == path).unwrap()
}

fn ace(path: &str, access: Access) -> Ace {
    Ace {
        path: path.into(),
        access,
    }
}

/// An agent reads a folder and then has it hidden, while another one begins to guard a folder in there: before,
/// between or after the first one's steps. It reads nothing there any more, or its start is refused.
#[test]
fn a_hidden_folder_is_not_read_through_another_guard_in_it() {
    let recorded = [ace(OUTER, Access::ReadOnly), ace(TOP, Access::RootAnchor)];
    let planned = [ace(OUTER, Access::Hidden), ace(TOP, Access::RootAnchor)];
    let shut = grants::shut(&recorded, &planned);
    assert_eq!(
        shut.iter().map(|root| root.path).collect::<Vec<_>>(),
        [OUTER]
    );
    for other_comes in 0..3 {
        let mut folders = Folders::with(&[entry(0, 3, FULL, &GROUP)]);
        folders.guard(OUTER, R, Access::ReadOnly);
        for step in 0..3 {
            if step == other_comes {
                folders.guard(INNER, Q, Access::ReadOnly);
            }
            match step {
                0 => folders.clear(&shut[0], R),
                1 => {
                    let hidden = converge(folders.list(OUTER), R, Access::Hidden, true).unwrap();
                    if let Some(hidden) = hidden {
                        folders.0[at(OUTER)].0 = hidden;
                    }
                }
                _ => folders.hand_on(OUTER),
            }
        }
        let refused = folders.lets_more(INNER, OUTER, R);
        let reads = [OUTER, INNER, LAST].map(|path| reads_tree(folders.list(path), R));
        assert!(refused || reads == [false; 3], "{other_comes}: {reads:?}");
        assert_eq!(folders.has(INNER, Q), READ);
    }
}

/// An agent's start hands its entry on to a folder while another one hides the folder around it, at any moment
/// of that: in the end the folder has just what the one it is in has.
#[test]
fn a_folder_follows_the_list_that_is_there_in_the_end() {
    use std::cell::{Cell, RefCell};
    let mut came_between = 0;
    for moment in 0..8 {
        let mut folders = Folders::with(&[entry(0, 3, FULL, &GROUP)]);
        let first = converge(folders.list(TOP), Q, Access::Modify, true).unwrap();
        folders.0[0].0 = first.unwrap();
        for below in [at(OUTER), at(INNER)] {
            let from = passed(&folders.0[below - 1].0);
            let now = handed(&folders.0[below].0, &from, Q).unwrap();
            folders.0[below].0 = now.unwrap();
        }
        let (folders, step) = (RefCell::new(folders), Cell::new(0));
        let other = || {
            if step.replace(step.get() + 1) == moment {
                folders.borrow_mut().guard(OUTER, R, Access::Hidden);
            }
        };
        let look = || {
            other();
            Ok::<_, ()>(folders.borrow().list(INNER).to_vec())
        };
        let write = || {
            other();
            let from = passed(folders.borrow().list(INNER));
            other();
            let now = handed(folders.borrow().list(LAST), &from, Q).unwrap();
            if let Some(now) = now {
                folders.borrow_mut().0[at(LAST)].0 = now;
            }
            Ok(())
        };
        assert_eq!(crate::edit::following(look, write), Ok(Some(())));
        if step.get() > moment {
            came_between += 1;
        } else {
            folders.borrow_mut().guard(OUTER, R, Access::Hidden);
        }
        let folders = folders.borrow();
        assert_eq!(folders.has(INNER, Q), folders.has(LAST, Q), "{moment}");
    }
    assert!((3..8).contains(&came_between), "{came_between}");
}

/// A guarded path that is missing, or is a link, which counts as missing: the folder above keeps what it has and
/// what comes to be there takes what that one passes on.
#[test]
fn the_folder_above_a_guarded_path_that_is_missing_is_kept() {
    let hooks = r"C:\mira\shop\.git\hooks";
    let profile = BoundaryProfile {
        container: "crazyagent.test".into(),
        capabilities: vec![Capability::InternetClient],
        read_roots: vec![],
        opened: vec![],
        write_roots: vec![TOP.into()],
        guarded: vec![Guarded {
            path: hooks.into(),
            guard: Guard::ReadOnly,
        }],
        active_processes: 8,
        project: None,
        grants: r"C:\mira\state\grants".into(),
    };
    let roles = plan(&profile, |path| !same(path, hooks)).unwrap();
    let git = roles
        .iter()
        .find(|role| same(&role.path, r"C:\mira\shop\.git"));
    let git = git.expect("the folder above has a role").access;
    assert_eq!((git, git.rights().below), (Access::KeepEntries, MODIFY));
}

/// A shared record of the first version, as a helper left it that came to its end or was stopped before its
/// write: the next guard keeps the owner's list, and takes what is there for a helper's in the first case only, as
/// that record does not say what was there before.
#[test]
fn a_shared_record_of_the_version_before_is_gone_on_with() {
    let own = list(&[entry(0, 0, FULL, &GROUP)]);
    let one = converge(&own, R, Access::ReadOnly, true).unwrap().unwrap();
    let two = converge(&one, Q, Access::ReadOnly, true).unwrap().unwrap();
    let hex = |list: &[u8]| -> String { list.iter().map(|byte| format!("{byte:02x}")).collect() };
    let text = format!(
        "crazyagent-win-protected 1\n0 0 {} {} {OUTER}\n",
        hex(&own),
        hex(&two)
    );
    let old = snapshot::decode(&text).unwrap();
    for (now, changed) in [(&two, false), (&one, true)] {
        let next = guard(Some(&old[0]), OUTER, R, true, now, &two, &Gone::default()).unwrap();
        assert_eq!(next.changed, changed);
        assert_eq!(next.original, old[0].original);
        assert!(snapshots(&[next]).starts_with(snapshot::HEADER));
    }
}

/// A shared record of the version after that one tells a path whose release had begun to give it back by naming the
/// same list twice: what the owner took off such a path stays off, and what a guard kept the owner from seeing
/// comes back on any other one. It is written again with that state.
#[test]
fn a_shared_record_that_names_a_list_twice_says_that_the_path_is_given_back() {
    let other = entry(0, 3, READ, Q);
    let own = [entry(0, 3, FULL, &GROUP)];
    let whole = list(&[&own[..], std::slice::from_ref(&other)].concat());
    let set = converge(&whole, R, Access::Hidden, true).unwrap().unwrap();
    assert_eq!(set, list(&own), "the guard took the other one off");
    let hex = |list: &[u8]| -> String { list.iter().map(|byte| format!("{byte:02x}")).collect() };
    let reach = [Reach {
        container: R,
        wrote: false,
        own: false,
    }];
    let gone = Gone {
        reaches: &reach,
        ..Gone::default()
    };
    for (before, comes_back) in [(hex(&set), false), ("-".to_owned(), true)] {
        let (whole, set) = (hex(&whole), hex(&set));
        let text = format!("crazyagent-win-protected 2\n1 1 {whole} {set} {before} {OUTER}\n");
        let old = snapshot::decode(&text).unwrap();
        assert_eq!(old[0].back.is_some(), !comes_back);
        assert_eq!(snapshot::decode(&snapshots(&old)).unwrap(), old);
        let now = list(&[own.to_vec(), vec![entry(1, 3, READ, &GROUP)]].concat());
        let last = snapshot::release(&old[0], (&now, true), R, &gone, false).unwrap();
        let held = last.list.unwrap_or(now);
        assert_eq!(parts(&held).contains(&other), comes_back);
    }
}

/// A guard that counts as standing, though the list is not the one a start would write, lets no packaged
/// program in that the written one keeps out.
#[test]
fn a_guard_that_counts_as_standing_lets_nobody_do_more() {
    const NET: [u8; 16] = [1, 2, 0, 0, 0, 0, 0, 15, 3, 0, 0, 0, 1, 0, 0, 0];
    let others = |list: &[u8]| without(list, R).unwrap().unwrap_or_else(|| list.to_vec());
    let lets = |list: &[u8]| {
        let all = entries(list).unwrap();
        let packages = all.iter().filter(|one| package(one.sid) && one.allows);
        packages.fold(0, |mask, one| mask | specific(one.mask))
    };
    let (mut stood, mut looked) = (0, 0);
    for role in [Access::ReadOnly, Access::Hidden] {
        for sid in [R, Q, &ALL_APPLICATION_PACKAGES[..], &NET] {
            for mask in [READ, MODIFY, FULL, 0x2, 0x4_0000, 0x1000_0000, 0x4000_0000] {
                for flags in [0, 3, 0x0b, 0x10, 0x13] {
                    for folder in [false, true] {
                        let group = entry(0, flags & 0x10 | 3, FULL, &GROUP);
                        let now = list(&[group, entry(0, flags, mask, sid)]);
                        let Some(wanted) = converge(&now, R, role, folder).unwrap() else {
                            continue;
                        };
                        looked += 1;
                        let same = crate::places::same_entries(&others(&now), &others(&wanted));
                        if !same || beyond(&now, &wanted, R, true).unwrap() {
                            continue;
                        }
                        stood += 1;
                        let more = lets(&now) & !lets(&wanted) & !READ;
                        assert_eq!(more, 0, "{role:?} {mask:x} {flags:x}");
                        if role == Access::Hidden {
                            assert_eq!(beyond(&now, &wanted, R, false), Ok(false));
                        }
                    }
                }
            }
        }
    }
    assert!(stood > 0 && stood < looked, "{stood} of {looked}");
}

/// The line of a root whose role is another one now does not read as the mark of an ended guard, beside one that
/// does.
#[test]
fn an_old_root_beside_its_new_role_is_no_mark() {
    let roles = [Access::ReadExecute, Access::Modify, Access::RootAnchor];
    for was in roles {
        for now in roles {
            for marked in [false, true] {
                let recorded = [ace(OUTER, Access::ReadOnly), ace(TOP, was)];
                let mut done = vec![ace(TOP, now)];
                if marked {
                    done = grants::begun(&done, &[TOP]);
                }
                let saved = grants::with_roots(&recorded, grants::ended(&done, &[OUTER]));
                assert!(!grants::has_ended(&saved, TOP), "{was:?} {now:?}");
                assert!(grants::has_ended(&saved, OUTER), "{was:?} {now:?}");
                assert_eq!(grants::unfinished(&saved, TOP), marked, "{was:?} {now:?}");
            }
        }
    }
}

/// A folder whose guard ended and one around it that is hidden now are gone through in one walk.
#[test]
fn an_ended_guard_in_a_hidden_folder_is_walked_with_it() {
    let roots = [INNER, OUTER].map(|path| Root { path, wrote: false });
    let walks = walks(&roots, &[]);
    assert_eq!(walks.len(), 1);
    assert_eq!(walks[0][0].path, OUTER);
    assert!(walks[0].iter().all(|root| within(root.path, OUTER)));
    assert_eq!(walks[0].len(), 2);
}
