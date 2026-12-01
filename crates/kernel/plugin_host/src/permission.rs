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
/// plugin store's eight, the namespace's record put and delete, and the refused call. A
/// plugin may never emit one of these.
pub const ENGINE_PLUGIN_KINDS: [&str; 11] = [
    "AppPluginSwitched",
    "AppPluginCodeSwitched",
    "AppPluginTrusted",
    "AppPluginBound",
    "AppPluginUnbound",
    "AppPluginForgotten",
    "AppPluginCodeApproved",
    "AppPluginAdvancedSet",
    "RecordPut",
    "RecordDeleted",
    "CallRefused",
];

/// One capability's facts from its `.cap` file: its dotted name, the lowest tier that may
/// call it, the permission a caller needs and the event kinds a call emits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Permission {
    pub name: &'static str,
    pub tier: Tier,
    pub needs: &'static str,
    pub emits: &'static [&'static str],
}

/// One `<stem>.events` permission: reading the plugin event kinds of a plugin-served stem
/// that emits, at the highest tier among the stem's emitting capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventPermission {
    pub name: &'static str,
    pub stem: &'static str,
    pub tier: Tier,
}

/// One bundled code plugin's grant from its `plugin.toml`: its id, its tier, the
/// permissions it holds, whether it is essential, so its switch stays locked on, and the
/// capability stems it serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledGrant {
    pub plugin: &'static str,
    pub tier: Tier,
    pub permissions: &'static [&'static str],
    pub essential: bool,
    pub capabilities: &'static [&'static str],
}
