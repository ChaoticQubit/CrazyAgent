use crate::back::Root;
use crate::held::Declared;
use crate::plan::{Access, Ace, MODIFY, READ_EXECUTE, same, within};
use crate::profile::check_path;

/// The first line of every grants record, naming its format and version.
pub const HEADER: &str = "crazyagent-win-grants 3";
/// The first line of a record from before the roots being cleared were named, which is read still: its roles
/// only allow (DEC-193). Any other version is refused.
const HEADER_BEFORE: &str = "crazyagent-win-grants 2";
/// The most entries one record holds: the plans of two profiles, each far below it.
pub const ENTRIES_MAX: usize = 4096;
/// The largest record the helper reads: every entry at the longest path a profile allows.
pub const RECORD_BYTES_MAX: usize = ENTRIES_MAX * 1040;

const ACCESSES: [(Access, &str); 9] = [
    (Access::ReadExecute, "readexecute"),
    (Access::Modify, "modify"),
    (Access::RootAnchor, "rootanchor"),
    (Access::RootKeep, "rootkeep"),
    (Access::ReadOnly, "readonly"),
    (Access::Hidden, "hidden"),
    (Access::Anchor, "anchor"),
    (Access::KeepEntries, "keepentries"),
    (Access::Pass, "pass"),
];

/// The words for a root that is being cleared, and for one the container could write in.
const CLEARS: &str = "clears";
const CLEARS_WRITTEN: &str = "clearswritten";

/// A root the container is being taken off with all below it: some of its entries there are gone and some are
/// not, until the record names the root no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clearing {
    pub path: String,
    pub wrote: bool,
}

/// What the boundary keeps for one container: the access entries it put on paths, and the roots a helper is
/// clearing of them or was when it was stopped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    pub entries: Vec<Ace>,
    pub clearing: Vec<Clearing>,
}

impl Record {
    /// What a helper may change without the turn by this record, which is the one that is saved: all below the
    /// roots it names as being cleared, and below the paths it names as ones whose list what is below is to
    /// follow ([`begun`], [`ended`]). Input: the folders it is about to go through.
    ///
    /// # Panics
    ///
    /// When the record names one of them not so.
    pub fn declares(&self, paths: &[&str]) -> Declared {
        let marked = self.entries.iter().map(|entry| entry.path.as_str());
        let marked =
            marked.filter(|path| unfinished(&self.entries, path) || has_ended(&self.entries, path));
        let clearing = self.clearing.iter().map(|root| root.path.as_str());
        let declared = Declared::new(clearing.chain(marked).map(str::to_owned).collect());
        for path in paths {
            declared.names(path);
        }
        declared
    }
}

impl From<Vec<Ace>> for Record {
    /// A record of entries with no root being cleared.
    fn from(entries: Vec<Ace>) -> Self {
        Self {
            entries,
            clearing: Vec::new(),
        }
    }
}

fn keyword(access: Access) -> &'static str {
    let (_, word) = ACCESSES
        .iter()
        .find(|(known, _)| *known == access)
        .expect("every access has a keyword");
    word
}

/// Writes a record as text: the header, then one `keyword path` line per entry and per root being cleared,
/// each ending in a newline. Input: the record. Output: the text, or the refusal when there are more than 4096.
pub fn encode(record: &Record) -> Result<String, &'static str> {
    if record.entries.len() + record.clearing.len() > ENTRIES_MAX {
        return Err("too many granted paths to record");
    }
    let entries = record.entries.iter();
    let entries = entries.map(|entry| (keyword(entry.access), &entry.path));
    let clearing = record.clearing.iter().map(|root| {
        let word = if root.wrote { CLEARS_WRITTEN } else { CLEARS };
        (word, &root.path)
    });
    let mut text = format!("{HEADER}\n");
    for (word, path) in entries.chain(clearing) {
        assert_eq!(check_path(path), Ok(()));
        text.push_str(&format!("{word} {path}\n"));
    }
    assert!(text.len() <= RECORD_BYTES_MAX);
    Ok(text)
}

/// Reads a record written by [`encode`], refusing anything else rather than guessing which
/// paths still hold a grant: the header first, known keywords only, plain drive paths, no
/// empty or carriage-return lines, at most 4096 lines. A record of the version before names no root being
/// cleared. Input: the text. Output: the record, or the refusal.
pub fn decode(text: &str) -> Result<Record, &'static str> {
    const DAMAGED: &str = "the record of granted paths is damaged";
    if text.len() > RECORD_BYTES_MAX {
        return Err(DAMAGED);
    }
    let body = text.strip_suffix('\n').ok_or(DAMAGED)?;
    let mut lines = body.split('\n');
    let clears = match lines.next() {
        Some(HEADER) => true,
        Some(HEADER_BEFORE) => false,
        _ => return Err(DAMAGED),
    };
    let mut record = Record::default();
    for (at, line) in lines.enumerate() {
        let (word, path) = line.split_once(' ').ok_or(DAMAGED)?;
        check_path(path).map_err(|_| DAMAGED)?;
        if at == ENTRIES_MAX {
            return Err(DAMAGED);
        }
        let path = path.to_owned();
        if clears && matches!(word, CLEARS | CLEARS_WRITTEN) {
            let wrote = word == CLEARS_WRITTEN;
            record.clearing.push(Clearing { path, wrote });
            continue;
        }
        let known = ACCESSES.iter().find(|(_, known)| *known == word);
        let (access, _) = *known.ok_or(DAMAGED)?;
        record.entries.push(Ace { path, access });
    }
    assert!(record.entries.len() + record.clearing.len() <= ENTRIES_MAX);
    Ok(record)
}

/// The roots one start or release clears: the ones it found and the ones another helper of the container did
/// not come to the end of, each once, written in when one of the two says so. Inputs: both. Output: the roots.
pub fn to_clear<'a>(found: &[Root<'a>], left: &'a [Clearing]) -> Vec<Root<'a>> {
    let left = left.iter().map(|root| Root {
        path: &root.path,
        wrote: root.wrote,
    });
    let mut roots: Vec<Root<'a>> = Vec::new();
    for root in found.iter().copied().chain(left) {
        match roots.iter_mut().find(|known| same(known.path, root.path)) {
            Some(known) => known.wrote |= root.wrote,
            None => roots.push(root),
        }
    }
    assert!(roots.len() <= found.len() + ENTRIES_MAX);
    roots
}

/// The lines for some roots that are being cleared.
pub fn clearing(roots: &[Root<'_>]) -> Vec<Clearing> {
    let clearing = roots.iter().map(|root| Clearing {
        path: root.path.to_owned(),
        wrote: root.wrote,
    });
    clearing.collect()
}

/// The lines a helper leaves for the roots it did not come to the end of, some of whose entries are gone: of the ones
/// it goes through those that are not done, and the ones an earlier helper left that it does not reach. A root it
/// does not reach lost nothing by it and gets no line. Inputs: the roots it goes through, the ones that are done and
/// the lines it does not reach. Output: the lines.
pub fn still_clearing(through: &[Root<'_>], done: &[&str], away: &[Clearing]) -> Vec<Clearing> {
    let left = through.iter().copied();
    let left: Vec<Root<'_>> = left
        .filter(|root| !done.iter().any(|done| same(done, root.path)))
        .collect();
    clearing(&to_clear(&left, away))
}

/// Whether a plan gives the container below a root that an earlier helper left no less than it can still have there,
/// by the role that is nearest around the root. So what is left of its entries may stay, and what is gone of them
/// comes again with the plan's. Inputs: the plan and the root.
pub fn given_again(planned: &[Ace], root: &Clearing) -> bool {
    let around = planned
        .iter()
        .filter(|plan| plan.access != Access::Pass && within(&root.path, &plan.path));
    let nearest = around.max_by_key(|plan| plan.path.len());
    let may_have = if root.wrote { MODIFY } else { READ_EXECUTE };
    nearest.is_some_and(|plan| plan.access.rights().below & may_have == may_have)
}

/// Whether a start takes the container's entries off something below a path of its plan, those that came from the
/// path, too, so that all below is gone through again though the path itself has all it gets. What is in a guard that
/// ends is given on with that one. Inputs: the roots the start clears and the path. Output: the answer, no for a start
/// that takes nothing back.
pub fn cleared_below(roots: &[Root<'_>], path: &str) -> bool {
    roots.iter().any(|root| within(root.path, path))
}

/// Whether what an earlier helper cleared and did not come to the end of lies in a path or around it, so that
/// the container's entries may lack below the path. Inputs: the roots that one left and the path.
pub fn lacks_below(left: &[Clearing], path: &str) -> bool {
    let touches = |root: &Clearing| within(&root.path, path) || within(path, &root.path);
    left.iter().any(touches)
}

/// The recorded paths to withdraw before the new plan applies: a path the plan no longer
/// names; a path whose inheritance a recorded role cut where the plan names one that does
/// not cut or only passes, so its own access list comes back first; and a folder the container could
/// write in where the plan names a role with less, since what the container made there may have entries
/// of its own. A path the record only passes is none of these ([`passed`]). Any other change of role is
/// made in place when the plan applies. Paths compare without regard to case, as Windows does; each
/// comes once, in record order. Inputs: the record and the new plan. Output: the paths.
pub fn withdrawn<'a>(recorded: &'a [Ace], planned: &[Ace]) -> Vec<&'a str> {
    let mut paths: Vec<&'a str> = Vec::new();
    for entry in recorded.iter().filter(|entry| entry.access != Access::Pass) {
        let role = planned.iter().find(|plan| same(&plan.path, &entry.path));
        let kept = role.is_some_and(|plan| {
            let cut_ends = entry.access.cuts() && !plan.access.cuts();
            let narrower = entry.access.writes_below() && !plan.access.writes_below();
            plan.access != Access::Pass && !cut_ends && !narrower
        });
        if !kept && !paths.iter().any(|path| same(path, &entry.path)) {
            paths.push(&entry.path);
        }
    }
    assert!(paths.len() <= recorded.len());
    assert!(
        paths
            .iter()
            .all(|path| recorded.iter().any(|entry| entry.path == *path))
    );
    paths
}

/// The planned guards on paths the container could do more on until now than the guard lets it, each once with
/// whether it could write there: what it has on things below may be more than the guard, and goes before the
/// guard comes. A finished start records its guards before the folders around them, so a guard that comes after
/// one is from a start that was stopped, as is one that is not done yet ([`unfinished`]). Inputs: the record and
/// the new plan. Output: the paths.
pub fn shut<'a>(recorded: &[Ace], planned: &'a [Ace]) -> Vec<Root<'a>> {
    let mut shut: Vec<Root<'a>> = Vec::new();
    for guard in planned.iter().filter(|plan| plan.access.shuts()) {
        let path = guard.path.as_str();
        let first = |wanted: &dyn Fn(Access) -> bool, here: bool| {
            let at = |entry: &Ace| within(path, &entry.path) && (!here || same(path, &entry.path));
            recorded
                .iter()
                .position(|entry| wanted(entry.access) && at(entry))
        };
        let before = |more: Option<usize>, guarded: Option<usize>| {
            more.is_some_and(|more| guarded.is_none_or(|guarded| guarded > more))
        };
        let hides = guard.access == Access::Hidden;
        let guards = |access: Access| access == Access::Hidden || (!hides && access.shuts());
        let reads = |access: Access| hides && !matches!(access, Access::Pass | Access::Hidden);
        let more = first(&|access| access.writes_below() || reads(access), false);
        let wrote = first(&Access::writes_below, false);
        let stopped = more.is_some() && unfinished(recorded, path);
        if (stopped || before(more, first(&guards, true)))
            && !shut.iter().any(|seen| same(seen.path, path))
        {
            let wrote = before(wrote, first(&Access::shuts, true));
            shut.push(Root { path, wrote });
        }
    }
    assert!(shut.len() <= planned.len());
    shut
}

/// The recorded folders the container passed and the new plan does not name, each once, in record
/// order. Inputs: the record and the new plan. Output: the paths.
pub fn passed<'a>(recorded: &'a [Ace], planned: &[Ace]) -> Vec<&'a str> {
    let mut paths: Vec<&'a str> = Vec::new();
    for entry in recorded.iter().filter(passes) {
        let named = planned.iter().any(|plan| same(&plan.path, &entry.path));
        if !named && !paths.iter().any(|path| same(path, &entry.path)) {
            paths.push(&entry.path);
        }
    }
    assert!(paths.len() <= recorded.len());
    paths
}

/// The ways a second run of the container leaves to the runs beside it: every recorded folder the
/// container passed that the new plan does not name as one it passes, each once, in record order.
/// Inputs: the record and the new plan. Output: the entries, which stay open and in the record.
pub fn left_to_others(recorded: &[Ace], planned: &[Ace]) -> Vec<Ace> {
    let ways: Vec<Ace> = planned.iter().filter(passes).cloned().collect();
    let left = passed(recorded, &ways).into_iter().map(|path| Ace {
        path: path.to_owned(),
        access: Access::Pass,
    });
    left.collect()
}

fn passes(entry: &&Ace) -> bool {
    entry.access == Access::Pass
}

/// The record kept while the boundary changes from one plan to the next: every recorded
/// entry, then each planned entry not already in it, so a launch interrupted at any step
/// still knows every path that may hold a grant. Inputs: the record and the new plan.
/// Output: both lists merged.
pub fn union(recorded: &[Ace], planned: &[Ace]) -> Vec<Ace> {
    let mut entries = recorded.to_vec();
    for entry in planned {
        if !entries.contains(entry) {
            entries.push(entry.clone());
        }
    }
    assert!(entries.len() <= recorded.len() + planned.len());
    entries
}

/// What a record still holds after a part of it was taken back: every entry, with its own role,
/// of a path that is not done. A guarded path that is done is in it no more, so it guards nothing
/// for the other records. Inputs: the record and the paths not done. Output: those entries in
/// record order.
pub fn undone(recorded: &[Ace], paths: &[&str]) -> Vec<Ace> {
    let kept = recorded
        .iter()
        .filter(|entry| paths.iter().any(|path| same(path, &entry.path)));
    let kept: Vec<Ace> = kept.cloned().collect();
    assert!(kept.len() <= recorded.len());
    kept
}

/// The record of a start that is about to change what some paths pass on to what lies below them: each of
/// those is named twice until all below it has that, so a start that was stopped is known by it. Inputs:
/// the record, which names each of the paths, and the paths. Output: the record to save first.
pub fn begun(recorded: &[Ace], paths: &[&str]) -> Vec<Ace> {
    let mut entries = recorded.to_vec();
    for path in paths.iter().filter(|path| !unfinished(recorded, path)) {
        let named = recorded
            .iter()
            .rfind(|entry| !passes(entry) && same(&entry.path, path));
        entries.push(named.expect("the record names the path").clone());
    }
    assert!(paths.iter().all(|path| unfinished(&entries, path)));
    entries
}

/// Whether a start was stopped before all below a path had what the path passes on ([`begun`]), or a
/// release after the path's guard ended ([`ended`]). Inputs: the record and the path.
pub fn unfinished(recorded: &[Ace], path: &str) -> bool {
    recorded.iter().enumerate().any(|(index, entry)| {
        !passes(&entry) && same(&entry.path, path) && recorded[..index].contains(entry)
    })
}

/// How often the record names a path whose guard ended.
const ENDED: usize = 3;

/// The record while what lies below some paths, whose guards ended, still has what the guards passed on:
/// each of those is named three times as a path that is read, which guards nothing for the other records.
/// Inputs: the record and the paths. Output: the record to save.
pub fn ended(recorded: &[Ace], paths: &[&str]) -> Vec<Ace> {
    let mut entries = recorded.to_vec();
    for path in paths {
        let named = Ace {
            path: (*path).to_owned(),
            access: Access::ReadExecute,
        };
        let there = reads(&entries, path);
        entries.extend(std::iter::repeat_n(named, ENDED.saturating_sub(there)));
    }
    assert!(paths.iter().all(|path| has_ended(&entries, path)));
    entries
}

/// The record once the guards on some paths are taken back: marked as [`ended`] has it, and without the roles
/// that guarded them, also where a path stays in the record as a root the container could write in. A role the
/// plan has stays. Inputs: the record, the plan and the paths. Output: the record to save.
pub fn unguarded(mut recorded: Vec<Ace>, planned: &[Ace], paths: &[&str]) -> Vec<Ace> {
    recorded.retain(|entry| {
        let done = paths.iter().any(|path| same(path, &entry.path));
        !(entry.access.cuts() && done) || planned.contains(entry)
    });
    ended(&recorded, paths)
}

/// What a record is to hold, with the roots around each path in it whose guard ended ([`ended`]): a later helper
/// comes to such a path from the root on, past no link an agent made. Inputs: the record as it was and what it
/// is to hold. Output: the record to save.
pub fn with_roots(recorded: &[Ace], mut entries: Vec<Ace>) -> Vec<Ace> {
    let role = |entry: &&Ace| {
        let root = !entry.access.cuts() && entry.access != Access::Pass;
        root && !has_ended(recorded, &entry.path)
    };
    for root in recorded.iter().filter(role) {
        let around = entries.iter().any(|entry| {
            let inside = within(&entry.path, &root.path) && !same(&entry.path, &root.path);
            inside && has_ended(&entries, &entry.path)
        });
        if around && !entries.contains(root) {
            entries.push(root.clone());
        }
    }
    entries
}

/// Whether the record says that a path's guard ended and what lies below it is to follow ([`ended`]).
pub fn has_ended(recorded: &[Ace], path: &str) -> bool {
    reads(recorded, path) >= ENDED
}

fn reads(recorded: &[Ace], path: &str) -> usize {
    let named = recorded
        .iter()
        .filter(|entry| entry.access == Access::ReadExecute && same(&entry.path, path));
    named.count()
}

/// The recorded paths a plan does not keep whose guard ends with this container's, or that other ones guard,
/// as `saved` tells of a path. Inputs: the record, the plan and that answer. Output: the paths.
pub fn guards<'a>(
    recorded: &'a [Ace],
    planned: &[Ace],
    saved: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    let mut guards = withdrawn(recorded, planned);
    guards.retain(|path| {
        let mut roles = recorded.iter().filter(|entry| same(&entry.path, path));
        roles.any(|entry| entry.access.cuts()) || saved(path) || has_ended(recorded, path)
    });
    guards
}

/// The root a recorded path is that the container comes off with all below it, none for one that is a guard
/// alone ([`read_back`]). Inputs: the record, the plan and the path.
pub fn taken_off<'a>(recorded: &[Ace], planned: &[Ace], path: &'a str) -> Option<Root<'a>> {
    let wrote = |entry: &Ace| entry.access.writes_below() && same(&entry.path, path);
    let wrote = recorded.iter().any(wrote);
    (wrote || read_back(recorded, planned, path)).then_some(Root { path, wrote })
}

/// The roots a release takes the container off with all below them. Input: the record. Output: the roots.
pub fn off(recorded: &[Ace]) -> Vec<Root<'_>> {
    let paths = withdrawn(recorded, &[]).into_iter();
    paths
        .filter_map(|path| taken_off(recorded, &[], path))
        .collect()
}

/// The roots among some roles, in which the other ones lie.
pub fn granting(aces: &[Ace]) -> Vec<&str> {
    let roots = aces
        .iter()
        .filter(|ace| !ace.access.cuts() && ace.access != Access::Pass);
    roots.map(|ace| ace.path.as_str()).collect()
}

/// Whether the plan has a role on a folder around a path, whose entries the path inherits. Inputs: the plan
/// and the path.
pub fn granted_around(planned: &[Ace], path: &str) -> bool {
    let around = |plan: &Ace| within(path, &plan.path) && !same(path, &plan.path);
    planned
        .iter()
        .any(|plan| plan.access != Access::Pass && around(plan))
}

/// Whether the container comes off a recorded path and all below it because it read there. A path whose
/// guard ended ([`ended`]) is named as one that is read, too: where the plan grants a folder around it, the
/// container keeps what the path inherits, and the path only follows that folder. Inputs: the record, the
/// plan and the path.
pub fn read_back(recorded: &[Ace], planned: &[Ace], path: &str) -> bool {
    reads(recorded, path) > 0 && !(has_ended(recorded, path) && granted_around(planned, path))
}

/// The record once a start took back what its plan does not keep: the plan, and every recorded entry
/// but the roles on paths that are done, so that a guarded path that is done guards nothing for the
/// other records. Inputs: the record, the plan and the paths not done. Output: the entries.
pub fn taken_back(recorded: &[Ace], planned: &[Ace], undone: &[&str]) -> Vec<Ace> {
    let withdrawn = withdrawn(recorded, planned);
    let done = |entry: &Ace| {
        entry.access != Access::Pass
            && withdrawn.iter().any(|path| same(path, &entry.path))
            && !undone.iter().any(|path| same(path, &entry.path))
    };
    let kept: Vec<Ace> = recorded
        .iter()
        .filter(|entry| !done(entry))
        .cloned()
        .collect();
    union(&kept, planned)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROJECT: &str = r"C:\Users\mira\Projects\shop";
    const CONTEXT: &str = r"C:\Users\mira\Projects\shop\context";
    const GIT: &str = r"C:\Users\mira\Projects\shop\.git";
    const DOCUMENTS: &str = r"C:\Users\mira\Documents";
    const TOOLS: &str = r"C:\Tools";

    fn ace(path: &str, access: Access) -> Ace {
        Ace {
            path: path.into(),
            access,
        }
    }

    #[test]
    fn a_record_written_reads_back_the_same() {
        let record = [
            ace(CONTEXT, Access::ReadOnly),
            ace(r"C:\Users\mira\Projects\shop\keys", Access::Hidden),
            ace(GIT, Access::Anchor),
            ace(
                r"C:\Users\mira\Projects\shop\.crazyagent",
                Access::KeepEntries,
            ),
            ace(PROJECT, Access::RootAnchor),
            ace(DOCUMENTS, Access::RootKeep),
            ace(r"C:\Users\mira\Downloads", Access::Modify),
            ace(TOOLS, Access::ReadExecute),
            ace(r"C:\Users\mira", Access::Pass),
        ];
        assert_eq!(record.len(), ACCESSES.len(), "every role once");
        let record = Record {
            entries: record.into(),
            clearing: vec![clears(PROJECT, true), clears(CONTEXT, false)],
        };
        let text = encode(&record).unwrap();
        assert!(text.starts_with("crazyagent-win-grants 3\n"));
        assert!(text.contains("\nreadonly C:\\Users\\mira\\Projects\\shop\\context\n"));
        assert!(text.contains("\nrootanchor C:\\Users\\mira\\Projects\\shop\n"));
        assert!(text.contains("\nrootkeep C:\\Users\\mira\\Documents\n"));
        assert!(text.ends_with('\n'));
        assert_eq!(decode(&text).unwrap(), record);
        let empty = Record::default();
        assert_eq!(encode(&empty).unwrap(), format!("{HEADER}\n"));
        assert_eq!(decode(&encode(&empty).unwrap()).unwrap(), empty);
    }

    fn clears(path: &str, wrote: bool) -> Clearing {
        let path = path.to_owned();
        Clearing { path, wrote }
    }

    /// A record of the version before is read, and only the new one names roots that are being cleared.
    #[test]
    fn a_record_of_the_version_before_is_read() {
        let entries = vec![ace(PROJECT, Access::Modify), ace(CONTEXT, Access::ReadOnly)];
        let text = encode(&entries.clone().into()).unwrap();
        let before = text.replace(HEADER, HEADER_BEFORE);
        assert_ne!(text, before);
        assert_eq!(decode(&before).unwrap(), entries.into());
        let clearing = format!("{HEADER_BEFORE}\nclears {PROJECT}\n");
        assert!(decode(&clearing).is_err());
        assert!(decode(&clearing.replace(HEADER_BEFORE, HEADER)).is_ok());
    }

    /// What a helper changes without the turn is what its record names: a root it clears, a path it hands on.
    #[test]
    fn a_record_declares_what_it_clears_and_what_follows() {
        let record = Record {
            entries: ended(&begun(&[ace(TOOLS, Access::Modify)], &[TOOLS]), &[CONTEXT]),
            clearing: vec![clears(DOCUMENTS, true)],
        };
        record.declares(&[TOOLS, CONTEXT, DOCUMENTS]);
        record.declares(&[&format!(r"{CONTEXT}\old")]);
    }

    #[test]
    #[should_panic(expected = "the record names what is changed without the turn")]
    fn a_root_that_is_only_granted_is_not_declared() {
        let record = Record::from(vec![ace(PROJECT, Access::Modify)]);
        record.declares(&[PROJECT]);
    }

    /// What a record declares is no leave to change a file before the walk it is in is looked at.
    #[test]
    #[should_panic(expected = "a walk is looked at before a file in it is changed")]
    fn a_declared_folder_is_still_looked_at_before_a_file_in_it_is_changed() {
        let record = Record {
            entries: Vec::new(),
            clearing: vec![clears(TOOLS, false)],
        };
        let declared = record.declares(&[TOOLS]);
        let held = crate::held::Held::default();
        held.takes(crate::held::Holds::File).as_declared(&declared);
    }

    /// What an earlier helper left is cleared with the rest, each root once.
    #[test]
    fn roots_an_earlier_helper_left_are_cleared_too() {
        let found = [Root {
            path: PROJECT,
            wrote: false,
        }];
        let left = [clears(&PROJECT.to_uppercase(), true), clears(TOOLS, false)];
        let roots = to_clear(&found, &left);
        assert_eq!(
            clearing(&roots),
            [clears(PROJECT, true), clears(TOOLS, false)]
        );
        for (path, lacks) in [(PROJECT, true), (CONTEXT, true), (DOCUMENTS, false)] {
            assert_eq!(lacks_below(&left[..1], path), lacks, "{path}");
        }
        assert!(lacks_below(&[clears(CONTEXT, false)], PROJECT));
    }

    /// A start that clears a folder in a path gives all below that path again, and one that clears nothing walks
    /// nowhere.
    #[test]
    fn what_is_cleared_in_a_path_comes_again_with_it() {
        let root = |path| Root { path, wrote: true };
        for (cleared, again) in [
            (&[root(TOOLS)][..], false),
            (&[root(TOOLS), root(CONTEXT)], true),
            (&[root(PROJECT)], true),
            (&[], false),
        ] {
            assert_eq!(cleared_below(cleared, PROJECT), again, "{cleared:?}");
        }
        assert!(!cleared_below(&[root(PROJECT)], CONTEXT));
    }

    #[test]
    fn a_line_stays_for_what_is_half_done_only() {
        let root = |path, wrote| Root { path, wrote };
        let through = [root(PROJECT, true), root(TOOLS, false)];
        let away = [clears(DOCUMENTS, true)];
        let lines = |done: &[&str], away: &[Clearing]| still_clearing(&through, done, away);
        assert_eq!(
            lines(&[], &away),
            [clears(PROJECT, true), clears(TOOLS, false), away[0].clone()]
        );
        assert_eq!(
            lines(&[&PROJECT.to_lowercase()], &[]),
            [clears(TOOLS, false)]
        );
        assert_eq!(lines(&[PROJECT, TOOLS], &away), away);
        assert!(lines(&[PROJECT, TOOLS], &[]).is_empty());
    }

    #[test]
    fn what_an_earlier_helper_left_stays_only_where_the_plan_gives_no_less() {
        let wrote = clears(PROJECT, true);
        for (access, again) in [
            (Access::RootAnchor, true),
            (Access::RootKeep, true),
            (Access::Modify, true),
            (Access::ReadExecute, false),
            (Access::ReadOnly, false),
            (Access::Hidden, false),
            (Access::Pass, false),
        ] {
            let plan = [ace(PROJECT, access)];
            assert_eq!(given_again(&plan, &wrote), again, "{access:?}");
        }
        assert!(given_again(
            &[ace(PROJECT, Access::ReadExecute)],
            &clears(PROJECT, false)
        ));
        let hidden = [ace(PROJECT, Access::Hidden)];
        assert!(!given_again(&hidden, &clears(PROJECT, false)));
        assert!(!given_again(&[], &wrote), "the plan gives nothing there");
        assert!(!given_again(&[ace(CONTEXT, Access::Modify)], &wrote));

        let guarded = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
        ];
        assert!(!given_again(&guarded, &clears(CONTEXT, true)));
        assert!(given_again(&guarded, &clears(GIT, true)));
        let inside = [
            ace(CONTEXT, Access::Modify),
            ace(PROJECT, Access::ReadExecute),
        ];
        assert!(given_again(&inside, &clears(CONTEXT, true)));
        assert!(!given_again(&inside, &wrote));
    }

    #[test]
    fn a_damaged_record_is_refused_not_guessed() {
        let good = encode(&vec![ace(PROJECT, Access::Modify)].into()).unwrap();
        for bad in [
            String::new(),
            "crazyagent-win-grants 1\n".to_owned(),
            good.replace("grants 3", "grants 1"),
            good.replace("modify", "denywrite"),
            good.replace("modify", "own"),
            good.replace(PROJECT, r"Projects\shop"),
            good.replace('\n', "\r\n"),
            format!("{good}\n"),
            good.replace("modify ", "modify"),
            good.replace(PROJECT, ""),
        ] {
            assert!(decode(&bad).is_err(), "{bad:?}");
        }
        let many: Vec<Ace> = (0..=ENTRIES_MAX)
            .map(|n| ace(&format!(r"C:\r{n}"), Access::Modify))
            .collect();
        assert!(encode(&many.clone().into()).is_err());
        assert!(encode(&many[..ENTRIES_MAX].to_vec().into()).is_ok());
        let one_more = Record {
            entries: many[..ENTRIES_MAX].to_vec(),
            clearing: vec![clears(PROJECT, true)],
        };
        assert!(encode(&one_more).is_err());
        let listed: String = (0..=ENTRIES_MAX)
            .map(|n| format!("modify C:\\r{n}\n"))
            .collect();
        assert!(decode(&format!("{HEADER}\n{listed}")).is_err());
        assert!(decode(&"x".repeat(RECORD_BYTES_MAX + 1)).is_err());
    }

    #[test]
    fn a_guard_that_comes_to_a_folder_the_container_wrote_in_is_told() {
        let [guard, root] = [ace(CONTEXT, Access::ReadOnly), ace(PROJECT, Access::Modify)];
        let plan = [guard.clone(), root.clone()];
        let comes = |path, wrote| vec![Root { path, wrote }];
        let wrote = || comes(CONTEXT, true);
        assert_eq!(shut(std::slice::from_ref(&root), &plan), wrote());
        let stopped = union(std::slice::from_ref(&root), &plan);
        assert_eq!(shut(&stopped, &plan), wrote(), "after a start was stopped");
        let refused = begun(&union(&[], &plan), &[CONTEXT, PROJECT]);
        let first = shut(&refused, &plan);
        assert_eq!(
            first,
            comes(CONTEXT, false),
            "after the first start was refused"
        );
        assert!(shut(&plan, &plan).is_empty(), "a guard that was there");
        assert!(shut(&[], &plan).is_empty(), "the first start");
        let reads = ace(PROJECT, Access::ReadExecute);
        assert!(
            shut(std::slice::from_ref(&reads), &plan).is_empty(),
            "nothing was written there"
        );
        let anchored = [ace(CONTEXT, Access::Anchor), root.clone()];
        assert_eq!(shut(&anchored, &plan), wrote(), "it wrote below an anchor");

        let hidden = [ace(CONTEXT, Access::Hidden), root.clone()];
        let read = || comes(CONTEXT, false);
        assert_eq!(shut(&plan, &hidden), read(), "what it read is hidden");
        assert_eq!(
            shut(std::slice::from_ref(&reads), &hidden),
            read(),
            "what it read by the folder around it is hidden"
        );
        assert_eq!(shut(&[root], &hidden), wrote(), "what it wrote is hidden");
        let stopped = union(&plan, &hidden);
        assert_eq!(shut(&stopped, &hidden), read(), "after a start was stopped");
        assert!(shut(&hidden, &hidden).is_empty(), "it was hidden");
        assert!(shut(&hidden, &plan).is_empty(), "less was read there");
        for guards in [&plan, &hidden] {
            let stopped = begun(guards, &[CONTEXT]);
            assert_eq!(shut(&stopped, guards), read(), "not all below is done");
        }
    }

    #[test]
    fn a_path_is_withdrawn_when_it_leaves_the_plan_or_its_cut_ends() {
        let before = [
            ace(CONTEXT, Access::ReadOnly),
            ace(GIT, Access::Anchor),
            ace(PROJECT, Access::RootAnchor),
            ace(DOCUMENTS, Access::Modify),
            ace(TOOLS, Access::ReadExecute),
        ];
        let after = [
            ace(r"c:\users\MIRA\projects\shop\.GIT", Access::KeepEntries),
            ace(CONTEXT, Access::Modify),
            ace(r"c:\users\MIRA\projects\shop", Access::Modify),
            ace(DOCUMENTS, Access::ReadExecute),
            ace(r"C:\New", Access::Modify),
        ];
        assert_eq!(
            withdrawn(&before, &after),
            [CONTEXT, DOCUMENTS, TOOLS],
            "a cut that ends, a grant that narrows and a dropped one are withdrawn; a cut changed to \
             another cut and a root no longer anchored change in place"
        );
        let stopped = union(&before, &after);
        assert!(
            withdrawn(&stopped, &after).contains(&DOCUMENTS),
            "a start that was stopped before it was done does it again"
        );
        assert!(withdrawn(&before, &before).is_empty());
        assert!(withdrawn(&[], &after).is_empty());
        assert_eq!(
            withdrawn(&before, &[]),
            [CONTEXT, GIT, PROJECT, DOCUMENTS, TOOLS]
        );
        let doubled = [
            ace(GIT, Access::Anchor),
            ace(r"C:\USERS\mira\Projects\shop\.git", Access::KeepEntries),
        ];
        assert_eq!(withdrawn(&doubled, &[]), [GIT], "each path once");
        assert!(
            withdrawn(&doubled, &[ace(GIT, Access::Hidden)]).is_empty(),
            "an interrupted change listing two cuts keeps the path cut"
        );
        assert!(
            withdrawn(
                &[ace(PROJECT, Access::Modify)],
                &[ace(PROJECT, Access::RootKeep)]
            )
            .is_empty(),
            "a root that starts to keep its entries needs no withdrawal"
        );
    }

    #[test]
    fn a_way_is_closed_by_itself_and_a_grant_that_becomes_a_way_is_withdrawn_first() {
        let before = [
            ace(PROJECT, Access::Modify),
            ace(DOCUMENTS, Access::Pass),
            ace(TOOLS, Access::Pass),
            ace(r"C:\USERS\mira", Access::Pass),
        ];
        let after = [
            ace(PROJECT, Access::Pass),
            ace(DOCUMENTS, Access::Modify),
            ace(r"C:\Users\mira", Access::Pass),
        ];
        assert_eq!(withdrawn(&before, &after), [PROJECT]);
        assert_eq!(passed(&before, &after), [TOOLS]);
        assert_eq!(withdrawn(&before, &[]), [PROJECT]);
        assert_eq!(passed(&before, &[]), [DOCUMENTS, TOOLS, r"C:\USERS\mira"]);
        assert!(passed(&before, &before).is_empty());
    }

    #[test]
    fn a_second_run_leaves_the_first_ones_ways_open_and_in_the_record() {
        let first = [
            ace(PROJECT, Access::Modify),
            ace(DOCUMENTS, Access::Pass),
            ace(TOOLS, Access::Pass),
            ace(r"C:\Users\mira", Access::Pass),
        ];
        let second = [
            ace(PROJECT, Access::Modify),
            ace(TOOLS, Access::ReadExecute),
            ace(r"C:\USERS\mira", Access::Pass),
        ];
        let left = [ace(DOCUMENTS, Access::Pass), ace(TOOLS, Access::Pass)];
        assert_eq!(left_to_others(&first, &second), left);
        let kept = [&second[..], &left].concat();
        assert_eq!(
            passed(&kept, &[]),
            [r"C:\USERS\mira", DOCUMENTS, TOOLS],
            "the end of the last run closes them all"
        );
        assert!(left_to_others(&first, &first).is_empty());
    }

    /// Two agents guarded one path and each has a folder that cannot be taken back. Once both let go
    /// of the path, neither record guards it, while each still names its own folder and role.
    #[test]
    fn two_records_that_stay_do_not_keep_each_others_guarded_path() {
        let first = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
            ace(TOOLS, Access::ReadExecute),
        ];
        let second = [
            ace(CONTEXT, Access::ReadOnly),
            ace(DOCUMENTS, Access::Modify),
            ace(r"C:\Users\mira", Access::Pass),
        ];
        let guards = |record: &[Ace]| record.iter().any(|entry| entry.access.cuts());
        assert!(guards(&first) && guards(&second));
        let first = undone(&first, &[r"c:\users\MIRA\projects\shop"]);
        assert_eq!(first, [ace(PROJECT, Access::RootAnchor)]);
        let second = undone(&second, &[DOCUMENTS, r"C:\Users\mira"]);
        assert_eq!(
            second,
            [
                ace(DOCUMENTS, Access::Modify),
                ace(r"C:\Users\mira", Access::Pass)
            ]
        );
        assert!(!guards(&first) && !guards(&second));
        assert!(undone(&first, &[]).is_empty());
    }

    #[test]
    fn a_path_recorded_twice_stays_with_both_roles() {
        let both = [ace(GIT, Access::Anchor), ace(GIT, Access::Modify)];
        assert_eq!(undone(&both, &[GIT]), both);
    }

    #[test]
    fn the_record_kept_during_a_change_lists_both_profiles() {
        let before = [ace(PROJECT, Access::Modify), ace(DOCUMENTS, Access::Modify)];
        let after = [
            ace(PROJECT, Access::Modify),
            ace(DOCUMENTS, Access::ReadExecute),
        ];
        assert_eq!(
            union(&before, &after),
            [
                ace(PROJECT, Access::Modify),
                ace(DOCUMENTS, Access::Modify),
                ace(DOCUMENTS, Access::ReadExecute),
            ]
        );
        assert_eq!(union(&[], &after), after);
    }

    /// A root stays marked through every record written until its start is done, and no longer.
    #[test]
    fn a_root_that_is_not_handed_on_yet_stays_known() {
        let planned = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
            ace(TOOLS, Access::ReadExecute),
        ];
        let marked = begun(&planned, &[PROJECT, TOOLS]);
        assert_eq!(marked.len(), planned.len() + 2);
        assert_eq!(begun(&marked, &[PROJECT, TOOLS]), marked);
        let read = decode(&encode(&marked.clone().into()).unwrap())
            .unwrap()
            .entries;
        let narrower = [ace(PROJECT, Access::Modify)];
        for record in [
            read,
            union(&marked, &planned),
            undone(&marked, &[PROJECT, TOOLS]),
            taken_back(&marked, &planned, &[]),
            union(&marked, &narrower),
        ] {
            assert!(unfinished(&record, &PROJECT.to_uppercase()), "{record:?}");
            assert!(unfinished(&record, TOOLS), "{record:?}");
            assert!(!unfinished(&record, CONTEXT));
        }
        assert_eq!(withdrawn(&marked, &[]), [CONTEXT, PROJECT, TOOLS]);
        assert!(!unfinished(
            &union(&planned, &undone(&marked, &[])),
            PROJECT
        ));
    }

    /// A path whose guard ended guards nothing in any record written until what lies below it follows, and
    /// is taken back or guarded anew like any other path.
    #[test]
    fn a_path_whose_guard_ended_stays_known_and_guards_nothing() {
        let recorded = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
            ace(TOOLS, Access::ReadExecute),
        ];
        let marked = ended(&undone(&recorded, &[PROJECT, TOOLS]), &[CONTEXT]);
        assert_eq!(ended(&marked, &[CONTEXT]), marked);
        let read = decode(&encode(&marked.clone().into()).unwrap())
            .unwrap()
            .entries;
        let planned = [
            ace(PROJECT, Access::Modify),
            ace(DOCUMENTS, Access::ReadExecute),
        ];
        for record in [
            read,
            union(&marked, &planned),
            undone(&marked, &[PROJECT, CONTEXT]),
            taken_back(&marked, &planned, &[CONTEXT]),
        ] {
            assert!(has_ended(&record, &CONTEXT.to_uppercase()), "{record:?}");
            assert!(!has_ended(&record, TOOLS) && !has_ended(&record, PROJECT));
            assert!(!record.iter().any(|entry| entry.access.cuts()));
        }
        assert_eq!(withdrawn(&marked, &planned), [TOOLS, CONTEXT]);
        assert!(shut(&marked, &[ace(CONTEXT, Access::ReadOnly)]).len() == 1);
        assert!(!has_ended(&begun(&recorded, &[TOOLS]), TOOLS));
        assert!(!has_ended(&union(&planned, &undone(&marked, &[])), CONTEXT));
    }

    /// A path the container could write in and then guarded is a root to go through still when its guard is
    /// taken back, and guards nothing for the other records.
    #[test]
    fn a_root_whose_own_guard_ended_guards_nothing() {
        let recorded = vec![
            ace(CONTEXT, Access::Modify),
            ace(PROJECT, Access::RootAnchor),
            ace(CONTEXT, Access::ReadOnly),
        ];
        let still = unguarded(recorded.clone(), &[], &[CONTEXT]);
        assert_eq!(still[..2], recorded[..2]);
        assert!(has_ended(&still, CONTEXT));
        assert!(still.iter().all(|entry| !entry.access.cuts()));
        let guarded = unguarded(recorded.clone(), &recorded[2..], &[CONTEXT]);
        assert_eq!(guarded[..3], recorded, "the plan guards it again");
    }

    /// A start that took a guard away was stopped before all below the path followed: the next one takes
    /// nothing off it that the folder around it gives the container, and a start or release that grants
    /// nothing there does.
    #[test]
    fn a_path_whose_guard_ended_keeps_what_the_folder_around_it_gives() {
        let recorded = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
        ];
        let planned = [ace(PROJECT, Access::Modify)];
        let stopped = ended(&taken_back(&recorded, &planned, &[]), &[CONTEXT]);
        assert_eq!(withdrawn(&stopped, &planned), [CONTEXT]);
        assert!(!read_back(&stopped, &planned, CONTEXT));
        assert!(!read_back(
            &stopped,
            &[ace(PROJECT, Access::ReadExecute)],
            CONTEXT
        ));
        for elsewhere in [&[][..], &[ace(TOOLS, Access::ReadExecute)]] {
            assert!(read_back(&stopped, elsewhere, CONTEXT));
        }
        let way = [ace(PROJECT, Access::Pass)];
        assert!(
            read_back(&stopped, &way, CONTEXT),
            "a way gives nothing below it"
        );
        let reads = [ace(CONTEXT, Access::ReadExecute)];
        assert!(read_back(&reads, &planned, CONTEXT), "a root it read");
        assert!(!read_back(&recorded, &planned, CONTEXT), "a guard");
    }

    /// Two roles of one path are no mark: a record lists both while one takes the other's place.
    #[test]
    fn a_change_of_role_is_no_mark() {
        let both = [ace(PROJECT, Access::Modify), ace(PROJECT, Access::RootKeep)];
        assert!(!unfinished(&both, PROJECT));
        let marked = begun(&both, &[PROJECT]);
        assert_eq!(marked[2], ace(PROJECT, Access::RootKeep));
    }

    /// A guarded path the start took back guards nothing for others from then on; one that failed, a
    /// way and a path whose role only changes stay.
    #[test]
    fn a_guard_that_is_done_leaves_the_record_before_the_start_is() {
        let recorded = [
            ace(CONTEXT, Access::ReadOnly),
            ace(GIT, Access::Anchor),
            ace(PROJECT, Access::RootAnchor),
            ace(DOCUMENTS, Access::Hidden),
            ace(DOCUMENTS, Access::Pass),
        ];
        let planned = [ace(PROJECT, Access::Modify), ace(DOCUMENTS, Access::Modify)];
        assert_eq!(
            taken_back(&recorded, &planned, &[GIT]),
            [
                ace(GIT, Access::Anchor),
                ace(PROJECT, Access::RootAnchor),
                ace(DOCUMENTS, Access::Pass),
                ace(PROJECT, Access::Modify),
                ace(DOCUMENTS, Access::Modify),
            ]
        );
    }

    /// What a release left below a guard that ended stays recorded with the root around it alone.
    #[test]
    fn a_path_whose_guard_ended_stays_recorded_with_the_root_around_it() {
        let recorded = [
            ace(CONTEXT, Access::ReadOnly),
            ace(PROJECT, Access::RootAnchor),
            ace(DOCUMENTS, Access::Modify),
            ace(r"C:\Users", Access::Pass),
        ];
        let marks = ended(&[], &[CONTEXT]);
        let saved = with_roots(&recorded, marks.clone());
        assert_eq!(
            saved,
            [&marks[..], &[ace(PROJECT, Access::RootAnchor)]].concat()
        );
        assert_eq!(with_roots(&saved, marks.clone()), saved, "the next release");
        assert!(with_roots(&recorded, Vec::new()).is_empty(), "all is done");
        let inner = ended(&marks, &[PROJECT]);
        assert_eq!(with_roots(&inner, marks.clone()), marks, "no root, a guard");
    }
}
