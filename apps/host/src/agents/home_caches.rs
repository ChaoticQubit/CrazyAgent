use std::path::Path;

use kernel_processes::exec::End;
use kernel_sandbox::policy::HomeCaches;
use sdk::launch::Server;

use super::began::Began;
use super::{AgentCaps, Held};
use crate::layout::HostLayout;
use crate::project_policy::caches;
use crate::sdk_exec::{Leaves, torn_down};

/// What a run's home holds of its agent's caches: nothing to keep, or what goes to the shelf
/// when the run ends and what the runs that filled it had. Only macOS keeps any.
#[derive(Default)]
pub(super) struct Carried {
    #[cfg(target_os = "macos")]
    kept: Option<macos::Kept>,
}

/// The run whose home is about to start.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(super) struct Starting<'a> {
    pub(super) project: &'a Path,
    pub(super) agent: &'a str,
    pub(super) account: u64,
    pub(super) harness: &'a str,
    pub(super) began: &'a Began,
    pub(super) servers: Vec<&'a Server>,
    pub(super) in_checkout: bool,
    pub(super) choice: HomeCaches,
    pub(super) home: &'a Path,
}

/// Gives a new home the caches the project's choice allows this run. It never refuses: what
/// is unclear is set aside and logged, and nothing of this home is carried on. The caller
/// holds the agents lock, and the run's program has not started. Inputs: the layout and the
/// run. Output: what to carry from this home when the run ends.
pub(super) fn take_in(layout: &HostLayout, starting: &Starting<'_>) -> Carried {
    #[cfg(target_os = "macos")]
    return Carried {
        kept: macos::take_in(layout, starting),
    };
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (layout, starting);
        Carried::default()
    }
}

/// Ends a run's files: its caches move to the shelf unless a process of the run may still
/// live, then everything else is removed. Inputs: the layout, what the home carries, how the
/// run ended and the run's files.
pub(super) fn leave(layout: &HostLayout, carried: Carried, end: End, leaves: &Leaves) {
    #[cfg(target_os = "macos")]
    if let Some(kept) = carried.kept
        && end != End::Unconfirmed
    {
        macos::put_out(layout, &kept, &leaves.home);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (layout, carried, end);
    torn_down(&leaves.folder, &leaves.profile);
}

impl AgentCaps {
    /// Removes the tool caches of the projects the host no longer lists, and finishes any
    /// removal cut short. A project whose folder cannot be named, or a list that cannot be
    /// read, removes no project's caches. A project with a running agent keeps its caches.
    pub(crate) fn discard_removed_caches(&self) {
        let held = self.held();
        let kept = self.projects.all().and_then(|projects| {
            let listed = projects.iter().filter(|id| !self.projects.removed(id));
            let mut kept = listed
                .map(|id| self.projects.root(id))
                .collect::<Option<Vec<_>>>()?;
            let running = held.live.keys().filter_map(|id| held.records.get(id));
            kept.extend(running.map(|record| record.root.clone()));
            Some(kept)
        });
        caches::discard_unlisted(&self.layout, kept.as_deref());
        discard_strays(&self.layout, &held);
    }
}

/// Sets aside the shelves of agents that have no record or a discarded one, and none while a
/// record cannot be read. Inputs: the layout and what is held.
pub(super) fn discard_strays(layout: &HostLayout, held: &Held) {
    if !held.records.all_read() {
        return;
    }
    #[cfg(target_os = "macos")]
    macos::discard_strays(layout, held);
    #[cfg(not(target_os = "macos"))]
    let _ = layout;
}

#[cfg(target_os = "macos")]
mod macos {
    use std::collections::BTreeMap;
    use std::path::Path;

    use kernel_sandbox::home_cache::{self, Verdict};
    use kernel_sandbox::policy::HomeCaches;
    use serde::{Deserialize, Serialize};

    use super::{Held, HostLayout, Starting};
    use crate::agents::began::Had;
    use crate::agents::records::State;
    use crate::project_policy::caches::{Served, named, removing, served};

    pub(super) struct Kept {
        project: String,
        agent: String,
        account: u64,
        note: String,
    }

    /// One run that filled the caches: its harness, the number of its account, whether it worked
    /// in the owner's checkout or could write all of it, what it had and the tool servers it was
    /// given, by name.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub(super) struct Filler {
        pub(super) harness: String,
        pub(super) account: u64,
        pub(super) in_checkout: bool,
        pub(super) had: Had,
        pub(super) servers: BTreeMap<String, Served>,
    }

    impl Filler {
        /// Whether this run may not have what the other one left: it is another harness's or on
        /// another account, or it holds more, which a tool server or a key of one the other was
        /// not given is at every level.
        fn beyond(&self, other: &Self) -> bool {
            self.harness != other.harness
                || self.account != other.account
                || (self.in_checkout && !other.in_checkout)
                || self.had.wider_than(&other.had)
                || self.servers.iter().any(|(name, held)| {
                    !other.servers.get(name).is_some_and(|known| {
                        held.runs == known.runs && held.keys.is_subset(&known.keys)
                    })
                })
        }
    }

    /// The runs a shelf's note names, none when it cannot be read.
    pub(super) fn fillers(note: &str) -> Option<Vec<Filler>> {
        let named: Vec<Filler> = serde_json::from_str(note).ok()?;
        (!named.is_empty()).then_some(named)
    }

    /// Adds a run to those that filled the caches, naming only the narrowest: a run that has
    /// all one of them had adds nothing, and each that has all this one had goes.
    pub(super) fn joined(mut fillers: Vec<Filler>, run: Filler) -> Vec<Filler> {
        if fillers.iter().all(|one| one.beyond(&run)) {
            fillers.retain(|one| run.beyond(one));
            fillers.push(run);
        }
        fillers
    }

    /// What becomes of a shelf at a run's start. One only other accounts filled waits for them,
    /// save under Clear every launch. Inputs: the runs its note names, none when it cannot be
    /// read, the run and the project's choice.
    fn judged(fillers: Option<&[Filler]>, run: &Filler, choice: HomeCaches) -> Verdict {
        match (choice, fillers) {
            (_, None) | (HomeCaches::ClearEveryLaunch, _) => Verdict::Clear,
            (HomeCaches::Keep, Some(_)) => Verdict::Take,
            (HomeCaches::ClearWhenRaised, Some(fillers)) => {
                if !fillers.iter().any(|one| run.beyond(one)) {
                    Verdict::Take
                } else if fillers.iter().all(|one| one.account != run.account) {
                    Verdict::Leave
                } else {
                    Verdict::Clear
                }
            }
        }
    }

    pub(super) fn take_in(layout: &HostLayout, starting: &Starting<'_>) -> Option<Kept> {
        let project = named(starting.project)?;
        let run = Filler {
            harness: starting.harness.to_owned(),
            account: starting.account,
            in_checkout: starting.in_checkout || !starting.began.had.confined(),
            had: starting.began.had.clone(),
            servers: served(starting.servers.iter().copied()),
        };
        let judge = |note: &str| judged(fillers(note).as_deref(), &run, starting.choice);
        let mut held = None;
        removing(layout, |runtime| {
            let whose = (starting.agent, starting.account);
            let moved = home_cache::move_in(runtime, &project, whose, starting.home, judge);
            held = Some(moved?);
            Ok(())
        });
        let note = held.filter(|_| starting.choice != HomeCaches::ClearEveryLaunch)?;
        let before = note.as_deref().and_then(fillers).unwrap_or_default();
        Some(Kept {
            project,
            agent: starting.agent.to_owned(),
            account: starting.account,
            note: serde_json::to_string(&joined(before, run)).ok()?,
        })
    }

    pub(super) fn put_out(layout: &HostLayout, kept: &Kept, home: &Path) {
        removing(layout, |runtime| {
            let whose = (kept.agent.as_str(), kept.account);
            home_cache::move_out(runtime, &kept.project, whose, &kept.note, home)
        });
    }

    pub(super) fn discard_strays(layout: &HostLayout, held: &Held) {
        let kept: Vec<&str> = held
            .records
            .all()
            .filter(|record| record.state != State::Discarded)
            .map(|record| record.id.as_str())
            .collect();
        removing(layout, |runtime| {
            home_cache::set_aside_strays(runtime, &kept)
        });
    }

    #[cfg(test)]
    mod tests {
        use kernel_sandbox::policy::{AgentAccess, AgentNetwork, AgentPolicy};

        use super::*;
        use crate::agents::began::Began;
        use crate::project_policy::LaunchPaths;

        fn run(access: AgentAccess, network: AgentNetwork, hidden: &str) -> Filler {
            let policy = AgentPolicy {
                access,
                network,
                ..AgentPolicy::default()
            };
            let paths = LaunchPaths::under_hiding(policy, hidden);
            Filler {
                harness: "claude-code".into(),
                account: 7,
                in_checkout: false,
                had: Began::under(&paths, Path::new("/a/project")).had,
                servers: BTreeMap::new(),
            }
        }

        fn sandboxed() -> Filler {
            run(
                AgentAccess::Sandboxed,
                AgentNetwork::Open,
                "/a/project/keys",
            )
        }

        #[test]
        fn a_run_may_not_have_what_a_narrower_one_or_another_harness_left() {
            use AgentAccess::{Full, Sandboxed};
            let held = sandboxed();
            let sees_more = run(Sandboxed, AgentNetwork::Open, "/a/project/keys/old");
            let offline = run(Sandboxed, AgentNetwork::None, "/a/project/keys");
            let in_checkout = Filler {
                in_checkout: true,
                ..sandboxed()
            };
            let full = Filler {
                in_checkout: true,
                ..run(Full, AgentNetwork::Open, "/a/project/keys")
            };
            for wider in [&sees_more, &in_checkout, &full] {
                assert!(wider.beyond(&held), "{wider:?}");
                assert!(!held.beyond(wider), "{wider:?}");
            }
            assert!(held.beyond(&offline) && !offline.beyond(&held));
            let other = Filler {
                harness: "codex".into(),
                ..sandboxed()
            };
            assert!(other.beyond(&held) && held.beyond(&other));
            let another = Filler {
                account: 8,
                ..sandboxed()
            };
            assert!(another.beyond(&held) && held.beyond(&another));
        }

        /// A raise clears what the run's own account left, alone or with another, and leaves what
        /// only another account filled.
        #[test]
        fn a_shelf_of_another_account_waits_and_a_raise_clears_ones_own() {
            use HomeCaches::{ClearEveryLaunch, ClearWhenRaised, Keep};
            let on = |account, run| Filler { account, ..run };
            let own = || on(7, sandboxed());
            let raised = on(
                7,
                run(AgentAccess::Full, AgentNetwork::Open, "/a/project/keys"),
            );
            let theirs = || on(8, sandboxed());
            let cases = [
                (vec![own()], own(), Verdict::Take),
                (vec![own()], raised.clone(), Verdict::Clear),
                (vec![theirs()], own(), Verdict::Leave),
                (vec![theirs()], raised, Verdict::Leave),
                (vec![own(), theirs()], own(), Verdict::Clear),
            ];
            for (fillers, run, verdict) in cases {
                let judged = |choice| judged(Some(&fillers), &run, choice);
                assert_eq!(judged(ClearWhenRaised), verdict, "{fillers:?} {run:?}");
                assert_eq!(judged(Keep), Verdict::Take);
                assert_eq!(judged(ClearEveryLaunch), Verdict::Clear);
            }
            for choice in HomeCaches::ALL {
                assert_eq!(judged(None, &own(), choice), Verdict::Clear);
            }
        }

        fn given(keys: &[&str], run: Filler) -> Filler {
            let served = Served {
                runs: "a digest".into(),
                keys: keys.iter().map(|key| (*key).to_owned()).collect(),
            };
            Filler {
                servers: BTreeMap::from([("notes".to_owned(), served)]),
                ..run
            }
        }

        /// A server's key counts also after a run at Full access, which had every file but not
        /// the key; the run with the fewest servers stays named.
        #[test]
        fn a_server_or_a_key_more_is_more_at_every_level_and_one_less_is_not() {
            let full = || run(AgentAccess::Full, AgentNetwork::Open, "/a/project/keys");
            let plain = sandboxed();
            let served = given(&[], sandboxed());
            let keyed = given(&["NOTES_KEY"], sandboxed());
            for (more, less) in [(&served, &plain), (&keyed, &served), (&keyed, &full())] {
                assert!(more.beyond(less), "{more:?} {less:?}");
            }
            for (less, more) in [(&plain, &served), (&served, &keyed), (&keyed, &keyed)] {
                assert!(!less.beyond(more), "{less:?} {more:?}");
            }
            let named = joined(joined(vec![keyed.clone()], served), keyed);
            assert_eq!(named, [given(&[], sandboxed())]);
            assert_eq!(joined(named, plain.clone()), [plain]);
        }

        /// What was filled by runs of which neither holds the other's is cleared for each.
        #[test]
        fn the_narrowest_runs_stay_named_and_are_read_back_as_written() {
            let open = sandboxed();
            let offline = run(
                AgentAccess::Sandboxed,
                AgentNetwork::None,
                "/a/project/keys/old",
            );
            let full = run(AgentAccess::Full, AgentNetwork::Open, "/a/project/keys");
            let both = joined(joined(Vec::new(), open.clone()), offline.clone());
            assert_eq!(both, [open.clone(), offline.clone()]);
            assert_eq!(joined(both.clone(), full.clone()), both);
            assert_eq!(
                joined(vec![full], open.clone()),
                std::slice::from_ref(&open)
            );
            for run in [&open, &offline] {
                assert!(both.iter().any(|one| run.beyond(one)), "{run:?}");
            }
            let note = serde_json::to_string(&both).expect("a note");
            assert_eq!(fillers(&note), Some(both));
        }

        #[test]
        fn a_note_that_names_no_run_or_not_all_of_one_is_not_read() {
            let mut run = serde_json::to_value(sandboxed()).expect("a run");
            let note = serde_json::to_string(&[&run]).expect("a note");
            assert!(fillers(&note).is_some());
            let had = run["had"].as_object_mut().expect("what it had");
            had.remove("shared").expect("its shared folders");
            let unshared = serde_json::to_string(&[&run]).expect("a note");
            let lacking = note.replace(r#""network":"open","#, "");
            let unknown = note.replace(r#""network":"#, r#""later":1,"network":"#);
            let unserved = note.replace(r#","servers":{}"#, "");
            let unnumbered = note.replace(r#""account":7,"#, "");
            let spoils = [&lacking, &unknown, &unshared, &unserved, &unnumbered];
            for spoiled in ["", "[]", "{}"]
                .into_iter()
                .chain(spoils.map(String::as_str))
            {
                assert_ne!(spoiled, note);
                assert_eq!(fillers(spoiled), None, "{spoiled}");
            }
        }
    }
}
