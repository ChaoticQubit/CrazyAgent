use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use kernel_sandbox::paths;
use kernel_sandbox::policy::{AgentAccess, AgentNetwork, ToolCacheScope};
use kernel_sandbox::shared_folders::{SharedAccess, SharedFolders, SharedScope};
use kernel_sandbox::toolchains::Toolchain;

use serde::{Deserialize, Serialize};

use super::home_caches::Carried;
use crate::layout::shell_access;
use crate::project_policy::LaunchPaths;

/// What a running agent or shell was started with, and what its home holds of its caches.
pub(crate) struct Began {
    pub(crate) had: Had,
    pub(super) caches: Carried,
}

/// What a launch gave: its level, network, toolchains, hidden folders and extra read folders,
/// and for an agent its shared folders choice. Written down, it is read back only whole. Every
/// field takes part in the names of tool caches, so each is in one order for the same choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Had {
    access: AgentAccess,
    network: AgentNetwork,
    toolchains: Vec<Toolchain>,
    #[serde(deserialize_with = "Option::deserialize")]
    shared: Option<SharedFolders>,
    hidden: Vec<PathBuf>,
    reads: Vec<PathBuf>,
    shared_cache: bool,
}

/// What a project's terminal was given, kept for as long as something it started may run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Was {
    had: Had,
    /// The level it was opened at when the project's editor shows it, and no tab of the app does.
    pub(super) editor: Option<AgentAccess>,
}

impl Was {
    /// What a terminal is given. Inputs: what it began with and the editor's level, none for a tab.
    pub(super) fn given(began: &Began, editor: Option<AgentAccess>) -> Self {
        let had = began.had.clone();
        Self { had, editor }
    }

    /// Whether it ran inside a sandbox.
    pub(super) fn confined(&self) -> bool {
        self.had.access != AgentAccess::Full
    }

    /// Whether it is more than one opened in its place would get now. Inputs: what the project's
    /// saved choices launch with and its folder.
    pub(super) fn wider_than(&self, now: LaunchPaths, root: &Path) -> bool {
        let now = match self.editor {
            Some(level) => now.in_editor(level),
            None => Some(now),
        };
        now.is_none_or(|now| self.had.wider_than(&Began::shell(&now, root).had))
    }

    /// What an editor's terminal is given at Own branch, or else at Sandboxed, for a row.
    #[cfg(test)]
    pub(super) fn shown(branch: bool) -> Self {
        let policy = kernel_sandbox::policy::AgentPolicy::default();
        let began = Began::shell(&LaunchPaths::under(policy), Path::new("/"));
        let level = match branch {
            true => AgentAccess::OwnBranch,
            false => AgentAccess::Sandboxed,
        };
        Self::given(&began, Some(level))
    }
}

impl Began {
    /// Whether it runs inside a sandbox.
    pub(super) fn confined(&self) -> bool {
        self.had.access != AgentAccess::Full
    }

    /// What a launch gets. Inputs: the launch's paths and the project's folder.
    pub(crate) fn under(paths: &LaunchPaths, project: &Path) -> Self {
        let policy = paths.policy();
        let mut shared = policy.shared_folders.clone();
        shared.chosen.sort();
        shared.secrets.sort();
        let had = Had {
            access: policy.access,
            network: policy.network,
            toolchains: policy.allowed(project),
            shared: Some(shared),
            hidden: settled(paths.hidden_folders()),
            reads: settled(paths.read_folders()),
            shared_cache: policy.tool_cache == ToolCacheScope::Shared,
        };
        Self {
            had,
            caches: Carried::default(),
        }
    }

    /// Narrows the choices to what a sandbox granted. Inputs: whether it opened any shared
    /// folder to writes, and whether it holds a tool cache. Output: the same, holding no
    /// writing and no shared cache where it was given none.
    pub(super) fn granted(mut self, writable: bool, cached: bool) -> Self {
        self.had.shared_cache &= cached;
        if let Some(shared) = &mut self.had.shared
            && !writable
        {
            shared.access = SharedAccess::ReadOnly;
        }
        self
    }

    /// Holds what the run's home carries. Input: it. Output: the same.
    pub(super) fn carrying(mut self, caches: Carried) -> Self {
        self.caches = caches;
        self
    }

    /// What the owner's project shell gets, at the level [`shell_access`] gives and with no
    /// shared folders choice. Inputs: the launch's paths and the project's folder.
    pub(super) fn shell(paths: &LaunchPaths, project: &Path) -> Self {
        let mut began = Self::under(paths, project);
        began.had.access = shell_access(paths.policy().access);
        began.had.shared = None;
        began.had.shared_cache = false;
        began
    }

    /// Whether this holds more than a launch would get now, as [`Had::wider_than`] tells.
    pub(super) fn wider_than(&self, now: &Self) -> bool {
        self.had.wider_than(&now.had)
    }
}

impl Had {
    /// Whether this holds more than another launch gets. Input: what that one gets, called now.
    /// Output: true for a wider level and, unless the level now is Full access, which
    /// limits none of them, for a wider network, a toolchain no longer allowed, a folder or
    /// shared-back secret no longer shared, folders that are now Read-only, a folder now
    /// hidden that was open, an extra read folder no longer covered by one that is left, or a
    /// shared tool cache where each agent now has its own.
    pub(super) fn wider_than(&self, now: &Self) -> bool {
        if self.access.wider_than(now.access) {
            return true;
        }
        let widest = |network| AgentNetwork::ALL.iter().position(|each| *each == network);
        now.access != AgentAccess::Full
            && (widest(self.network) < widest(now.network)
                || self
                    .toolchains
                    .iter()
                    .any(|each| !now.toolchains.contains(each))
                || matches!((&self.shared, &now.shared), (Some(held), Some(next)) if more(held, next))
                || beyond(&now.hidden, &self.hidden)
                || beyond(&self.reads, &now.reads)
                || (self.shared_cache && !now.shared_cache))
    }
}

/// Each saved folder as the disk names it now, one that cannot be resolved as written, sorted and
/// each once.
fn settled(folders: &[String]) -> Vec<PathBuf> {
    let named =
        |text: &String| paths::canonical(Path::new(text)).unwrap_or_else(|_| PathBuf::from(text));
    let each: BTreeSet<PathBuf> = folders.iter().map(named).collect();
    each.into_iter().collect()
}

/// Whether one of `folders` is neither one of `covering` nor inside one.
fn beyond(folders: &[PathBuf], covering: &[PathBuf]) -> bool {
    folders
        .iter()
        .any(|folder| !covering.iter().any(|above| folder.starts_with(above)))
}

/// Whether the choice `held` reaches anything the choice `now` does not: a folder, writing
/// one, or a secret shared back.
fn more(held: &SharedFolders, now: &SharedFolders) -> bool {
    let lost = match (held.scope, now.scope) {
        (_, SharedScope::All) | (SharedScope::None, _) => false,
        (SharedScope::All, _) => true,
        (SharedScope::Chosen, _) => held.chosen.iter().any(|name| !now.shares(name)),
    };
    let writes = held.access == SharedAccess::ReadWrite
        && match held.scope {
            SharedScope::All => true,
            SharedScope::Chosen => !held.chosen.is_empty(),
            SharedScope::None => false,
        };
    lost || (writes && now.access == SharedAccess::ReadOnly)
        || held.secrets.iter().any(|path| {
            held.shares(path.split('/').next().unwrap_or_default()) && !now.secrets.contains(path)
        })
}

#[cfg(test)]
mod tests {
    use kernel_sandbox::policy::AgentPolicy;

    use super::*;

    #[test]
    fn a_toolchain_turned_off_or_a_narrower_network_is_more_than_now() {
        let folder = tempfile::tempdir().expect("a folder");
        let under = |text: &str| {
            let policy = serde_json::from_str::<AgentPolicy>(text).expect("a policy");
            Began::under(&LaunchPaths::under(policy), folder.path())
        };
        let on = r#"{"access":"sandboxed","toolchains":[{"toolchain":"rust","allowed":true}]}"#;
        let off = r#"{"access":"sandboxed","toolchains":[{"toolchain":"rust","allowed":false}]}"#;
        assert!(under(on).wider_than(&under(off)));
        assert!(!under(off).wider_than(&under(on)));
        let https = r#"{"access":"sandboxed","toolchains":[],"network":"https"}"#;
        let open = r#"{"access":"sandboxed","toolchains":[]}"#;
        assert!(under(open).wider_than(&under(https)));
        assert!(!under(https).wider_than(&under(open)));
        let full = r#"{"access":"full","toolchains":[],"network":"none"}"#;
        assert!(!under(on).wider_than(&under(full)));
        assert!(under(full).wider_than(&under(on)));
    }

    fn launched(access: &str, shared: &str) -> Began {
        let folder = tempfile::tempdir().expect("a folder");
        let text =
            format!(r#"{{"access":"{access}","toolchains":[],"shared_folders":{{{shared}}}}}"#);
        let policy = serde_json::from_str::<AgentPolicy>(&text).expect("a policy");
        Began::under(&LaunchPaths::under(policy), folder.path())
    }

    #[test]
    fn a_folder_taken_away_or_read_only_now_is_more_than_now_and_widening_is_not() {
        let narrowest_first = [
            r#""scope":"none""#,
            r#""scope":"chosen","chosen":["a"]"#,
            r#""scope":"chosen","chosen":["a","b"]"#,
            r#""scope":"all""#,
            r#""scope":"all","access":"read_write""#,
        ];
        for (wide, held) in narrowest_first.iter().enumerate() {
            for (narrow, now) in narrowest_first.iter().enumerate() {
                let more = launched("sandboxed", held).wider_than(&launched("sandboxed", now));
                assert_eq!(more, wide > narrow, "{held} then {now}");
            }
        }
        let none_written = r#""scope":"none","access":"read_write""#;
        let empty_written = r#""scope":"chosen","access":"read_write""#;
        for held in [none_written, empty_written] {
            let now = launched("sandboxed", r#""scope":"none""#);
            assert!(!launched("sandboxed", held).wider_than(&now), "{held}");
        }
        let written = r#""scope":"chosen","chosen":["a"],"access":"read_write""#;
        let read = r#""scope":"all""#;
        assert!(launched("sandboxed", written).wider_than(&launched("sandboxed", read)));
        let other = r#""scope":"chosen","chosen":["b"]"#;
        let first = r#""scope":"chosen","chosen":["a"]"#;
        assert!(launched("sandboxed", first).wider_than(&launched("sandboxed", other)));
        let full = launched("full", r#""scope":"none""#);
        assert!(!launched("sandboxed", read).wider_than(&full));
    }

    #[test]
    fn a_secret_no_longer_shared_back_is_more_than_now() {
        let with = r#""secrets":["keys/.env"]"#;
        let without = r#""secrets":[]"#;
        let under = |shared| launched("sandboxed", shared);
        assert!(under(with).wider_than(&under(without)));
        assert!(!under(without).wider_than(&under(with)));
        let closed = r#""scope":"none","secrets":["keys/.env"]"#;
        assert!(!under(closed).wider_than(&under(r#""scope":"none""#)));
    }

    #[test]
    fn a_project_shell_holds_no_folder_choice() {
        let folder = tempfile::tempdir().expect("a folder");
        let under = |scope| {
            let text = format!(
                r#"{{"access":"sandboxed","toolchains":[],"shared_folders":{{"scope":"{scope}"}}}}"#
            );
            let policy = serde_json::from_str::<AgentPolicy>(&text).expect("a policy");
            Began::shell(&LaunchPaths::under(policy), folder.path())
        };
        assert!(!under("all").wider_than(&under("none")));
    }

    #[test]
    fn a_project_shell_of_an_own_branch_project_is_a_sandboxed_one() {
        let folder = tempfile::tempdir().expect("a folder");
        let under = |access| {
            let policy = AgentPolicy {
                access,
                ..AgentPolicy::default()
            };
            Began::shell(&LaunchPaths::under(policy), folder.path())
        };
        let branch = || under(AgentAccess::OwnBranch);
        assert!(!branch().wider_than(&under(AgentAccess::Sandboxed)));
        assert!(under(AgentAccess::Full).wider_than(&branch()));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_spelled_another_way_is_the_same_folder() {
        let folder = tempfile::tempdir().expect("a folder");
        let root = paths::canonical(folder.path()).expect("resolves");
        std::fs::create_dir_all(root.join("private/inner")).expect("folders");
        std::os::unix::fs::symlink("private", root.join("link")).expect("a link");
        let under = |hidden: &str| {
            let hidden = root.join(hidden).display().to_string();
            let policy = AgentPolicy {
                access: AgentAccess::Sandboxed,
                ..AgentPolicy::default()
            };
            Began::under(&LaunchPaths::under_hiding(policy, &hidden), &root)
        };
        assert!(!under("link").wider_than(&under("private")));
        assert!(!under("link").wider_than(&under("private/inner")));
        assert!(under("private/inner").wider_than(&under("link")));
        assert!(under("private").wider_than(&under("private-too")));
    }

    #[test]
    fn a_read_write_choice_that_opened_no_folder_loses_nothing_to_read_only() {
        let written = r#""scope":"all","access":"read_write""#;
        let read = r#""scope":"all""#;
        let held = || launched("sandboxed", written);
        assert!(
            held()
                .granted(true, false)
                .wider_than(&launched("sandboxed", read))
        );
        assert!(
            !held()
                .granted(false, false)
                .wider_than(&launched("sandboxed", read))
        );
    }
}
