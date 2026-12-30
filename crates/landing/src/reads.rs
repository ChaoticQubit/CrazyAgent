use crate::{Identity, object};

/// What [`crate::Verb::BranchTip`] has git print of a branch, its fields split by NUL.
pub(crate) const TIP_FORMAT: &str =
    "--format=%(refname)%00%(refname:short)%00%(HEAD)%00%(objectname)%00%(tree)";

/// Where a branch is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tip {
    pub commit: String,
    pub tree: String,
    /// Whether the repository's own checkout is on the branch, and no other ref takes its
    /// short name.
    pub checked_out: bool,
}

/// Reads the output of [`crate::Verb::BranchTip`]. Inputs: the branch and the output.
/// Output: where the branch is, or none for anything but one line about that very branch.
pub fn branch_tip(branch: &str, out: &[u8]) -> Option<Tip> {
    let line = std::str::from_utf8(out.strip_suffix(b"\n")?).ok()?;
    let fields: Vec<&str> = line.split('\0').collect();
    let [name, short, head, commit, tree] = fields[..] else {
        return None;
    };
    if name.strip_prefix("refs/heads/") != Some(branch) {
        return None;
    }
    Some(Tip {
        commit: object(commit).ok()?.to_owned(),
        tree: object(tree).ok()?.to_owned(),
        checked_out: match head {
            "*" => short == branch,
            " " => false,
            _ => return None,
        },
    })
}

/// Reads the output of [`crate::Verb::OwnerIdentity`] as git reads one key: the last value
/// of each counts, and of that its last line. Text before a key is a warning and is
/// skipped. Input: the output. Output: the identity, or none unless both are there and
/// not blank.
pub fn identity(out: &[u8]) -> Option<Identity> {
    let (mut name, mut email) = (None, None);
    for record in out.split(|byte| *byte == 0) {
        let record = String::from_utf8_lossy(record);
        let mut lines = record.split('\n');
        let slot = match lines.find(|line| matches!(*line, "user.name" | "user.email")) {
            Some("user.name") => &mut name,
            Some(_) => &mut email,
            None => continue,
        };
        let last = lines.next_back().unwrap_or_default();
        let last = last.strip_suffix('\r').unwrap_or(last);
        *slot = Some(last.to_owned()).filter(|value| !value.trim().is_empty());
    }
    Some(Identity {
        name: name?,
        email: email?,
    })
}

#[cfg(test)]
mod tests;
