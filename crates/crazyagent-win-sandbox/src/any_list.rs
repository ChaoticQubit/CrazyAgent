//! Every function that reads an access list from a disk, over lists any program may have put there: each list is read
//! or refused.
use crate::back::Reach;
use crate::cuts::{self, Found, Role};
use crate::others::Standing;
use crate::places::Kind;
use crate::plan::{Access, MODIFY, READ_EXECUTE};
use crate::private::{self, Facts};
use crate::snapshot::{self, Gone, Snapshot};
use crate::{dacl, front, handed, marks, owned, places, ways};
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

const PATH: &str = r"C:\mira\shop\keys";
const ONE: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0];
const OTHER: [u8; 20] = [1, 3, 0, 0, 0, 0, 0, 15, 2, 0, 0, 0, 8, 0, 0, 0, 4, 0, 0, 0];
const OWNER: [u8; 28] = [
    1, 5, 0, 0, 0, 0, 0, 5, 21, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 232, 3, 0, 0,
];
const CUTS: [Access; 4] = [
    Access::ReadOnly,
    Access::Hidden,
    Access::Anchor,
    Access::KeepEntries,
];
const LETS: [Access; 5] = [
    Access::ReadExecute,
    Access::Modify,
    Access::RootAnchor,
    Access::RootKeep,
    Access::Pass,
];

/// Numbers that look like any, and are the same each time.
struct Any(u64);

impl Any {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 >> 33).unwrap() % end
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    /// An entry of any type for any SID, with any number of bytes after it. Input: whether it came from above.
    fn entry(&mut self, above: bool) -> Vec<u8> {
        let sid = self.of(&[
            &ONE[..],
            &ONE,
            &OTHER,
            &OWNER,
            &dacl::ALL_APPLICATION_PACKAGES,
            &dacl::SYSTEM,
            &dacl::CREATOR_OWNER,
        ]);
        let mask = self.of(&[
            0,
            READ_EXECUTE,
            MODIFY,
            marks::RIGHTS,
            ways::WAY_RIGHTS,
            0x1000_0000,
            0xa000_0000,
            0x001f_01ff,
            u32::MAX,
        ]);
        let kind = self.of(&[0, 0, 0, 1, 1, 2, 5, 9, 10, 17, 0xff]);
        let flags = self.of(&[0, 0, 1, 3, 8, 11, 0xff]);
        let flags = match above {
            true => flags | 0x10,
            false => flags & self.of(&[0xef, 0xef, 0xff]),
        };
        let more = self.of(&[0, 0, 0, 4, 52, 300]);
        let mut entry = [
            &[kind, flags, 0, 0][..],
            &mask.to_le_bytes(),
            sid,
            &vec![1; more],
        ]
        .concat();
        if self.below(8) == 0 {
            entry.truncate(4 * (1 + self.below(6)));
        }
        if self.below(20) == 0 {
            let at = self.below(entry.len());
            entry[at] = self.below(256).to_le_bytes()[0];
        }
        let size = u16::try_from(entry.len()).unwrap().to_le_bytes();
        entry[2..4].copy_from_slice(&size);
        entry
    }

    /// A list, now and then one that is cut off, with room at its end or with a wrong count.
    fn list(&mut self, above: bool) -> Vec<u8> {
        let mut entries: Vec<_> = (0..self.below(5)).map(|_| self.entry(above)).collect();
        if !entries.is_empty() && self.below(4) == 0 {
            entries.push(entries[0].clone());
        }
        let mut list = [&[2, 0, 0, 0, 0, 0, 0, 0][..], &entries.concat()].concat();
        let size = u16::try_from(list.len()).unwrap().to_le_bytes();
        list[2..4].copy_from_slice(&size);
        list[4] = u8::try_from(entries.len()).unwrap();
        match self.below(20) {
            0 => list.truncate(self.below(list.len() + 1)),
            1 | 2 => list.extend([0; 12]),
            3 if list[4] > 0 => list[4] = self.below(9).to_le_bytes()[0],
            _ => {}
        }
        list
    }
}

/// What came to an end before its time, by the name of what was asked, and with which list.
type Ends = BTreeMap<String, String>;

fn ask<T>(ends: &mut Ends, name: &str, lists: &[&[u8]], asked: impl FnOnce() -> T) {
    if let Err(end) = catch_unwind(AssertUnwindSafe(|| drop(asked()))) {
        let text = end.downcast_ref::<String>().cloned();
        let text = text.or_else(|| end.downcast_ref::<&str>().map(|text| (*text).to_owned()));
        ends.entry(name.to_owned())
            .or_insert_with(|| format!("{text:?} {lists:?}"));
    }
}

fn plain(ends: &mut Ends, list: &[u8]) {
    let lists = &[list][..];
    let mut ask = |name: &str, asked: &dyn Fn()| ask(ends, name, lists, asked);
    for sid in [&ONE, &OTHER] {
        ask("without", &|| _ = dacl::without(list, sid));
        ask("without_any", &|| _ = dacl::without_any(list, sid));
        for mask in [READ_EXECUTE, MODIFY] {
            ask("holds_allow", &|| _ = dacl::holds_allow(list, sid, mask));
            ask("with_allow", &|| _ = dacl::with_allow(list, sid, mask));
            ask("without_allow", &|| {
                _ = dacl::without_allow(list, sid, mask)
            });
        }
        ask("reads", &|| _ = dacl::reads(list, sid));
        ask("reads_tree", &|| _ = dacl::reads_tree(list, sid));
        for folder in [true, false] {
            ask("reads_root", &|| _ = dacl::reads_root(list, sid, folder));
            ask("may_name", &|| _ = cuts::may_name(list, sid, folder));
            for access in CUTS.iter().chain(&LETS) {
                ask(&format!("converge {access:?}"), &|| {
                    _ = dacl::converge(list, sid, *access, folder);
                });
                ask(&format!("converged {access:?}"), &|| {
                    _ = marks::converged(list, sid, *access, folder);
                });
            }
        }
        ask("ways opened", &|| _ = ways::opened(list, sid));
        ask("ways closed", &|| _ = ways::closed(list, sid));
    }
    ask("marks split", &|| _ = marks::split(list));
    ask("ways split", &|| {
        let Ok((rest, ways)) = ways::split(list) else {
            return;
        };
        _ = ways::joined(&rest, &ways);
    });
    ask("open_to_agents", &|| _ = ways::open_to_agents(Some(list)));
    ask("everyones", &|| _ = ways::everyones(list));
    ask("administrators", &|| {
        _ = ways::left_to_administrators(&OWNER, list)
    });
    ask("owned of", &|| _ = owned::of(list));
    ask("for_creators", &|| _ = handed::for_creators(list));
    ask("other_writer", &|| {
        _ = dacl::other_writer(list, &OWNER, MODIFY)
    });
    ask("inherited_grantee", &|| {
        _ = dacl::inherited_grantee(list, &OWNER)
    });
    ask("held_only_by", &|| {
        _ = dacl::held_only_by(&OWNER, Some(list), &OWNER, MODIFY);
    });
    ask("label", &|| _ = dacl::label(list));
    ask("inherited_label", &|| _ = dacl::inherited_label(list));
    ask("let_in", &|| _ = front::let_in(list, &OWNER));
    ask("left_out", &|| _ = front::left_out(list, &OWNER));
    ask("uninherited", &|| _ = private::uninherited(list));
    for kind in [
        Kind::NullDevice,
        Kind::MountManager,
        Kind::UsersFolder,
        Kind::DriveRoot,
    ] {
        ask("is_open", &|| _ = kind.is_open(list));
        ask("place opened", &|| _ = kind.opened(list));
        ask("place closed", &|| _ = kind.closed(list));
    }
}

fn facts(list: &[u8], label: &[u8]) -> Facts {
    Facts {
        owner: OWNER.to_vec(),
        list: Some(list.to_vec()),
        label: Some(label.to_vec()),
        reparse: false,
        links: 1,
        remote: false,
    }
}

/// Inputs: a list, another one and the list the folder above passes on.
fn together(ends: &mut Ends, list: &[u8], other: &[u8], passed: &[u8]) {
    let lists = &[list, other, passed][..];
    let mut ask = |name: &str, asked: &dyn Fn()| ask(ends, name, lists, asked);
    for facts in [facts(list, other), facts(other, list)] {
        ask("judge", &|| _ = private::judge(&facts, &OWNER));
        ask("judge_folder", &|| {
            _ = private::judge_folder(&facts, &OWNER)
        });
        ask("judge_store", &|| {
            _ = private::judge_store_before_label(&facts, &OWNER);
        });
        ask("judge_program", &|| {
            _ = private::judge_program(&facts, &OWNER)
        });
        for agent in [None, Some(&ONE[..])] {
            ask("judge_home", &|| {
                _ = private::judge_home(&facts, agent, &OWNER)
            });
            ask("judge_handed_down", &|| {
                _ = private::judge_handed_down(&facts, passed, agent, &OWNER);
            });
        }
    }
    ask("same_entries", &|| _ = places::same_entries(list, other));
    ask("same_but_repeats", &|| {
        _ = places::same_but_repeats(list, other)
    });
    ask("handed uncut", &|| _ = handed::uncut(list, passed));
    for marked in [true, false] {
        ask("renewed", &|| _ = handed::renewed(list, passed, marked));
        ask("handed", &|| _ = handed::handed(list, passed, &ONE));
        ask("beyond", &|| _ = handed::beyond(list, passed, &ONE, marked));
        for cut in [true, false] {
            for whole in [true, false] {
                ask("follows", &|| {
                    _ = handed::follows(list, (cut, marked), passed, &ONE, whole);
                });
            }
            ask("lets", &|| {
                _ = cuts::lets(list, (cut, marked), passed, &ONE, || Ok(None));
            });
        }
    }
    for (wrote, own) in [(true, true), (true, false), (false, false)] {
        let reach = Reach {
            container: &ONE,
            wrote,
            own,
        };
        ask("reach without", &|| _ = reach.without(list, 1));
        ask("reach leaves", &|| _ = reach.leaves(list, 1));
    }
}

/// A path over the time of two guards: what each finds and writes, and what the last release gives back. Inputs: as
/// [`together`], and whether each list takes nothing from above.
fn guarded(ends: &mut Ends, list: &[u8], other: &[u8], passed: &[u8], (cut, later): (bool, bool)) {
    let lists = &[list, other, passed][..];
    let reach = |sid: &'static [u8]| Reach {
        container: sid,
        wrote: true,
        own: false,
    };
    let both = [reach(&ONE), reach(&OTHER)];
    let gone = |reaches| Gone {
        reaches,
        agents: &[&ONE, &OTHER],
        private: passed,
    };
    let found = |list, cut| Found {
        list,
        cut,
        folder: true,
    };
    for access in CUTS {
        let role = Role { sid: &ONE, access };
        let mut first: Option<Snapshot> = None;
        ask(ends, "cutting", lists, || {
            let edit = cuts::cutting(role, (PATH, found(list, cut)), None, &gone(&[]));
            first = edit.ok().and_then(|edit| edit.noted);
        });
        for saved in first
            .iter()
            .flat_map(|first| [first.clone(), first.clone().settled()])
        {
            let gone = gone(&both);
            let next = Role {
                sid: &OTHER,
                access,
            };
            let at = (PATH, found(other, later));
            ask(ends, "cutting again", lists, || {
                cuts::cutting(next, at, Some(&saved), &gone)
            });
            for access in LETS {
                let role = Role { sid: &ONE, access };
                ask(ends, "giving", lists, || {
                    cuts::giving(role, at, Some(&saved), &gone)
                });
                ask(ends, "needs", lists, || {
                    cuts::needs_by(role, found(other, later), Some(&saved), &gone)
                });
            }
            ask(ends, "as_found", lists, || {
                saved.as_found(other, later, &gone)
            });
            ask(ends, "without_container", lists, || {
                snapshot::without_container(&saved, Some((other, later)), &gone)
            });
            ask(ends, "lets guarded", lists, || {
                cuts::lets(other, (later, false), passed, &ONE, || {
                    Ok(Some(saved.clone()))
                })
            });
            for (here, around) in [(true, false), (false, true), (false, false)] {
                let standing = Standing { here, around };
                let found = found(other, later);
                ask(ends, "withdrawing", lists, || {
                    cuts::withdrawing(&ONE, found, Some(&saved), &gone, standing)
                });
                ask(ends, "stays", lists, || cuts::stays(&ONE, found, around));
            }
        }
    }
}

/// Entries of types Windows never makes, callback entries with data, entries for the agent, another one or nobody,
/// with anything after them, and lists that are cut off: whatever is on a disk, each answer comes, and the helper
/// goes on.
#[test]
fn any_list_on_a_disk_is_read_or_refused() {
    let mut any = Any(0x9e37_79b9_7f4a_7c15);
    let (mut ends, mut read) = (Ends::new(), 0);
    for _ in 0..20_000 {
        let (list, other, passed) = (any.list(false), any.list(false), any.list(true));
        read += u32::from(dacl::entries(&list).is_ok());
        plain(&mut ends, &list);
        together(&mut ends, &list, &other, &passed);
        let other = match any.below(3) {
            0 => list.clone(),
            1 => marks::converged(&list, &ONE, any.of(&CUTS), true)
                .ok()
                .flatten()
                .unwrap_or(other),
            _ => other,
        };
        let cuts = any.of(&[(true, true), (false, true), (false, false), (true, false)]);
        guarded(&mut ends, &list, &other, &passed, cuts);
    }
    assert!(ends.is_empty(), "{ends:#?}");
    assert!((10_000..20_000).contains(&read), "{read} lists were read");
}
