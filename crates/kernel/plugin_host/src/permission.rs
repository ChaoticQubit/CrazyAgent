/// The plugin tiers, lowest first; `Kernel` is a kernel module's capability, never a
/// plugin's tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Tier {
    Kernel,
    T1,
    T2,
    T3,
}

impl Tier {
    /// The tier a `plugin.toml` tier word names. Input: the word. Output: `T1`, `T2` or
    /// `T3` for `t1`, `t2` or `t3`, else `None`; no word names `Kernel`.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "t1" => Some(Self::T1),
            "t2" => Some(Self::T2),
            "t3" => Some(Self::T3),
            _ => None,
        }
    }
}

/// Every event kind the engine writes under its plugins aggregate and decodes on replay: the
/// plugin store's seven, the namespace's record put and delete, and the refused call. A
/// plugin may never emit one of these.
pub const ENGINE_PLUGIN_KINDS: [&str; 10] = [
    "AppPluginSwitched",
    "AppPluginCodeSwitched",
    "AppPluginTrusted",
    "AppPluginBound",
    "AppPluginUnbound",
    "AppPluginForgotten",
    "AppPluginCodeApproved",
    "RecordPut",
    "RecordDeleted",
    "CallRefused",
];

/// The stems the host itself serves that emit events, each stored under its own stem as the
/// provider id.
pub const HOST_EVENT_STEMS: [&str; 1] = ["questions"];

/// One capability's facts from its `.cap` file: its dotted name, the lowest tier that may
/// call it, the permission a caller needs and the event kinds a call emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permission {
    pub name: &'static str,
    pub tier: Tier,
    pub needs: &'static str,
    pub emits: &'static [&'static str],
}

/// One `<stem>.events` permission: reading the plugin event kinds of a served stem that
/// emits, at the highest tier among the stem's emitting capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventPermission {
    pub name: &'static str,
    pub stem: &'static str,
    pub tier: Tier,
}

/// One bundled code plugin's grant from its `plugin.toml`: its id, its tier, the
/// permissions it holds, whether it is essential, so its switch stays locked on, the
/// capability stems it serves and the plugin events it subscribes to, each
/// `<stem>.<Kind>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledGrant {
    pub plugin: &'static str,
    pub tier: Tier,
    pub permissions: &'static [&'static str],
    pub essential: bool,
    pub capabilities: &'static [&'static str],
    pub subscribes: &'static [&'static str],
}

/// Checks a plugin's subscriptions against its grant and the permission table, the one
/// check capgen runs at build and the grant table runs at load: each `<stem>.<Kind>` names
/// a stem the plugin serves or holds `<stem>.events` for, and a Kind some capability of
/// that stem emits. Inputs: the plugin's permissions, the stems it serves, its
/// subscriptions and the permission table. Output: nothing, or
/// `subscribes_stem_not_granted`, `subscribes_kind_not_emitted` or `subscribes_malformed`.
pub fn check_subscribes<P: AsRef<str>, C: AsRef<str>, S: AsRef<str>>(
    permissions: &[P],
    serves: &[C],
    subscribes: &[S],
    table: &[Permission],
) -> Result<(), &'static str> {
    check_subscribes_by(permissions, serves, subscribes, |stem, kind| {
        table.iter().any(|permission| {
            permission
                .name
                .split_once('.')
                .is_some_and(|(owner, _)| owner == stem)
                && permission.emits.contains(&kind)
        })
    })
}

/// [`check_subscribes`] with the emitted kinds read through a function, for a caller
/// whose capability table is not the generated one. Inputs: as [`check_subscribes`], with
/// `emitted(stem, kind)` telling whether a capability of the stem emits the kind. Output:
/// as [`check_subscribes`].
pub fn check_subscribes_by<P: AsRef<str>, C: AsRef<str>, S: AsRef<str>>(
    permissions: &[P],
    serves: &[C],
    subscribes: &[S],
    emitted: impl Fn(&str, &str) -> bool,
) -> Result<(), &'static str> {
    for subscription in subscribes {
        let Some((stem, kind)) = subscription
            .as_ref()
            .split_once('.')
            .filter(|(stem, kind)| !stem.is_empty() && !kind.is_empty())
        else {
            return Err("subscribes_malformed");
        };
        let granted = serves.iter().any(|served| served.as_ref() == stem)
            || permissions
                .iter()
                .any(|held| held.as_ref().strip_suffix(EVENTS_SUFFIX) == Some(stem));
        if !granted {
            return Err("subscribes_stem_not_granted");
        }
        if !emitted(stem, kind) {
            return Err("subscribes_kind_not_emitted");
        }
    }
    Ok(())
}

/// The suffix of the permission that reads a served stem's plugin events.
const EVENTS_SUFFIX: &str = ".events";
