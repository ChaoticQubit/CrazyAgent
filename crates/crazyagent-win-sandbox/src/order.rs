//! The order a release takes the guarded paths back in.
use crate::plan::{same, within};

/// One step of [`steps`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step<'a> {
    /// The container comes off the list of this folder alone, and nothing below it changes.
    Folder(&'a str),
    /// The guarded path gets its own list back, with what it inherits from the folder it is in.
    Guard(&'a str),
}

impl<'a> Step<'a> {
    fn path(&self) -> &'a str {
        match *self {
            Self::Folder(path) | Self::Guard(path) => path,
        }
    }
}

/// The steps that give every guarded path its own list back with no entry of the container on it,
/// its own or inherited: first the folders from a root down to the path, each after the one it is in,
/// and then the path, since a list that is given back inherits what the folder above has at that
/// moment. So a path can be looked at as soon as its own step is done, and a launch that comes next
/// finds no entry of this container on it. Inputs: the roots that are taken back and the guarded
/// paths. Output: the steps, each path once.
pub fn steps<'a>(roots: &[&str], guards: &[&'a str]) -> Vec<Step<'a>> {
    let mut steps: Vec<Step<'a>> = Vec::new();
    for guard in guards {
        if !steps.iter().any(|known| same(known.path(), guard)) {
            steps.push(Step::Guard(guard));
        }
    }
    for guard in guards {
        let above = guard.match_indices('\\').map(|(end, _)| &guard[..end]);
        for folder in above {
            let granted = roots.iter().any(|root| within(folder, root));
            if granted && !steps.iter().any(|known| same(known.path(), folder)) {
                steps.push(Step::Folder(folder));
            }
        }
    }
    steps.sort_by_key(|step| step.path().split('\\').count());
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = r"C:\mira\shop";
    const KEPT: &str = r"C:\mira\shop\.crazyagent";
    const CONTEXT: &str = r"C:\mira\shop\.crazyagent\context";
    const WORKTREE: &str = r"C:\mira\shop\.git\worktrees\w";
    const MODULES: &str = r"C:\mira\shop\.git\worktrees\w\modules";
    const KEYS: &str = r"C:\mira\.ssh";
    const KEY: &str = r"C:\mira\.ssh\old";

    /// A folder as Windows keeps it: whether its list passes nothing on from above, and whether the
    /// container is on it by an entry of its own or an inherited one.
    #[derive(Debug)]
    struct Folder {
        path: &'static str,
        cut: bool,
        own: bool,
        inherited: bool,
    }

    /// The folders of a run, parents first, with the entries its start left.
    fn granted() -> Vec<Folder> {
        let folder = |path, cut, own, inherited| Folder {
            path,
            cut,
            own,
            inherited,
        };
        vec![
            folder(PROJECT, false, true, false),
            folder(KEPT, true, true, false),
            folder(CONTEXT, true, true, false),
            folder(r"C:\mira\shop\.git", false, false, true),
            folder(r"C:\mira\shop\.git\worktrees", false, false, true),
            folder(WORKTREE, false, true, true),
            folder(MODULES, true, true, false),
            folder(KEYS, true, true, false),
            folder(KEY, true, true, false),
        ]
    }

    /// Does one step as Windows does: a list written to one folder alone changes nothing else, and one
    /// given back takes what is inherited from above and passes it on to what is not cut.
    fn done(folders: &mut [Folder], step: Step<'_>) {
        let at = folders.iter().position(|folder| folder.path == step.path());
        let at = at.expect("a folder of the run");
        folders[at].own = false;
        if matches!(step, Step::Folder(_)) {
            folders[at].inherited = false;
            return;
        }
        folders[at].cut = false;
        for index in at..folders.len() {
            let path = folders[index].path;
            if !within(path, step.path()) || folders[index].cut {
                continue;
            }
            let (parent, _) = path.rsplit_once('\\').expect("a folder above");
            let above = folders.iter().find(|folder| folder.path == parent);
            folders[index].inherited = above.is_some_and(|above| above.own || above.inherited);
        }
    }

    fn named(folders: &[Folder], path: &str) -> bool {
        let found = folders.iter().find(|folder| folder.path == path);
        found.is_some_and(|folder| folder.own || folder.inherited)
    }

    /// Whichever order the record has the paths in, each guarded one is free of the container right
    /// after its own step, and stays so.
    #[test]
    fn a_guarded_path_is_free_of_the_container_right_after_its_step() {
        let deepest_first = [MODULES, CONTEXT, KEY, KEPT, KEYS];
        let mut outermost_first = deepest_first;
        outermost_first.reverse();
        for guards in [deepest_first, outermost_first] {
            let mut folders = granted();
            let steps = steps(&[PROJECT, WORKTREE], &guards);
            for step in &steps {
                done(&mut folders, *step);
                if let Step::Guard(path) = step {
                    assert!(!named(&folders, path), "{path} {folders:?}");
                }
            }
            assert!(guards.iter().all(|path| !named(&folders, path)));
            assert!(folders.iter().all(|folder| !folder.cut));
        }
    }

    #[test]
    fn only_the_folders_between_a_root_and_a_guarded_path_are_steps_of_their_own() {
        assert_eq!(
            steps(
                &[&PROJECT.to_uppercase(), WORKTREE],
                &[CONTEXT, KEY, KEPT, CONTEXT]
            ),
            [
                Step::Folder(PROJECT),
                Step::Guard(KEY),
                Step::Guard(KEPT),
                Step::Guard(CONTEXT),
            ]
        );
        assert_eq!(steps(&[], &[CONTEXT]), [Step::Guard(CONTEXT)]);
        assert_eq!(steps(&[PROJECT], &[]), []);
    }
}
