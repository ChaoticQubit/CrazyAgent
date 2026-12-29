use serde_json::Value;

/// Each kind of work a host names, with the words for one of it and for more.
const KINDS: [(&str, &str, &str); 11] = [
    ("agents", "agent", "agents"),
    ("terminals", "project terminal", "project terminals"),
    ("workflows", "workflow run", "workflow runs"),
    ("sign_ins", "sign-in", "sign-ins"),
    ("installs", "harness install", "harness installs"),
    ("clones", "clone", "clones"),
    ("pushes", "commit or push", "commits or pushes"),
    ("copies", "folder copy", "folder copies"),
    ("moves", "folder move", "folder moves"),
    (
        "landings",
        "change set being landed",
        "change sets being landed",
    ),
    ("resets", "free reset being used", "free resets being used"),
];

fn counted(count: u64, one: &str, more: &str) -> Option<String> {
    (count > 0).then(|| format!("{count} {}", if count == 1 { one } else { more }))
}

/// The running work a host's `version` reply names, in words for the owner. A kind this
/// client does not know, or a host that names none, is counted without a name. Input: the
/// reply. Output: the words, which say so when the work is not known.
pub(crate) fn words(reply: &Value) -> String {
    let Some(total) = reply["agents"].as_u64() else {
        return "Unknown. The engine did not say.".to_owned();
    };
    let Some(work) = reply["work"].as_object() else {
        return counted(total, "piece of work", "pieces of work")
            .unwrap_or_else(|| "None".to_owned());
    };
    let of = |kind: &str| work.get(kind).and_then(Value::as_u64).unwrap_or(0);
    let other = work
        .iter()
        .filter(|(kind, _)| KINDS.iter().all(|(known, ..)| known != kind))
        .filter_map(|(_, count)| count.as_u64())
        .fold(0, u64::saturating_add);
    let named = KINDS
        .iter()
        .filter_map(|(kind, one, more)| counted(of(kind), one, more))
        .chain(counted(
            other,
            "other piece of work",
            "other pieces of work",
        ))
        .collect::<Vec<_>>()
        .join(", ");
    match (named.is_empty(), reply["uncounted"] == true) {
        (true, true) => "Unknown. The engine could not count it.".to_owned(),
        (true, false) => "None".to_owned(),
        (false, true) => format!("{named}, and work that could not be counted"),
        (false, false) => named,
    }
}
