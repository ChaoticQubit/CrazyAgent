use std::collections::{BTreeMap, BTreeSet};

use kernel_plugin_host::permission::{self, BundledGrant, HOST_EVENT_STEMS, Permission};
use sdk::Tier;

/// The most plugins one grant table may hold.
pub const PLUGINS_MAX: usize = 1_024;
/// The most permissions one plugin may be granted.
pub const PERMISSIONS_MAX: usize = 64;
/// The most capability stems one plugin may serve.
pub const SERVED_STEMS_MAX: usize = 16;

/// The kernel's grant table: per plugin id, its tier and the permissions it holds, and per
/// served capability stem, the one plugin that serves it, and per provider, the stem each
/// emitted Kind belongs to (none when two or more of its stems emit it). Built by the host
/// side from what each plugin asked for; a plugin never writes it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Grants {
    by_plugin: BTreeMap<&'static str, (Tier, BTreeSet<&'static str>)>,
    served: BTreeMap<&'static str, &'static str>,
    kinds: KindStems,
}

/// Per provider, per emitted Kind, the one served stem that emits it, or none when two or
/// more of the provider's stems emit it.
type KindStems = BTreeMap<&'static str, BTreeMap<&'static str, Option<&'static str>>>;

/// The end of a permission that reads another stem's plugin event kinds.
pub const EVENTS_SUFFIX: &str = ".events";

/// The tier a `<stem>.events` permission needs: the highest tier among the stem's
/// capabilities that emit, so reading the events needs the trust that writing them does.
/// Inputs: the stem and the permission table. Output: the tier, or `None` for a stem with
/// no emitting capability.
fn events_tier(stem: &str, permissions: &[Permission]) -> Option<permission::Tier> {
    permissions
        .iter()
        .filter(|p| p.name.split_once('.').map(|(s, _)| s) == Some(stem) && !p.emits.is_empty())
        .map(|p| p.tier)
        .max()
}

/// The stem each provider's emitted Kinds belong to, from the served stems and the
/// capabilities that emit. Inputs: the stem to provider map and the capabilities. Output:
/// per provider, per Kind, its one stem, or none when two or more stems emit it.
fn kind_stems(
    served: &BTreeMap<&'static str, &'static str>,
    permissions: &[Permission],
) -> KindStems {
    let mut kinds: KindStems = BTreeMap::new();
    let host = HOST_EVENT_STEMS.iter().map(|stem| (stem, stem));
    for (stem, provider) in served.iter().chain(host) {
        let emitting = permissions
            .iter()
            .filter(|p| p.name.split_once('.').map(|(s, _)| s) == Some(*stem));
        for capability in emitting {
            for kind in capability.emits {
                let by_kind = kinds.entry(*provider).or_default();
                let at = by_kind.entry(*kind).or_insert(Some(*stem));
                if *at != Some(*stem) {
                    *at = None;
                }
            }
        }
    }
    assert!(kinds.len() <= served.len() + HOST_EVENT_STEMS.len());
    kinds
}

/// The SDK tier of a plugin_host tier, variant for variant in the same order. Input: the
/// tier. Output: its SDK tier.
pub(crate) fn sdk_tier(tier: permission::Tier) -> Tier {
    match tier {
        permission::Tier::Kernel => Tier::Kernel,
        permission::Tier::T1 => Tier::T1,
        permission::Tier::T2 => Tier::T2,
        permission::Tier::T3 => Tier::T3,
    }
}

impl Grants {
    /// Builds the table from generated grants, checked against the generated permission
    /// table first: every granted permission is one some capability needs, or a
    /// `<stem>.events` of a served stem that emits, and none sits above the plugin's tier;
    /// every subscription passes the shared subscription check; no Kind is emitted by two
    /// stems one provider serves. Inputs: the bundled grants and the permission table. Each
    /// grant's capability stems become the stems it serves. Output: the table,
    /// `grants_unknown_permission`, `grants_events_unknown_stem`, `grants_tier_too_high`, a
    /// subscription refusal, `grants_kind_two_stems`, or a refusal of the shared and
    /// served-stem checks.
    pub fn from_table(
        grants: &[BundledGrant],
        permissions: &[Permission],
    ) -> Result<Self, &'static str> {
        if grants.len() > PLUGINS_MAX {
            return Err("grants_too_many");
        }
        let mut entries = Vec::with_capacity(grants.len());
        let served: Vec<(&'static str, &'static str)> = grants
            .iter()
            .flat_map(|grant| grant.capabilities.iter().map(|stem| (*stem, grant.plugin)))
            .collect();
        for grant in grants {
            for held in grant.permissions {
                let mut needing = permissions.iter().filter(|p| p.needs == *held).peekable();
                if needing.peek().is_none() {
                    let Some(stem) = held.strip_suffix(EVENTS_SUFFIX) else {
                        return Err("grants_unknown_permission");
                    };
                    let served_stem = HOST_EVENT_STEMS.contains(&stem)
                        || served.iter().any(|(served, _)| *served == stem);
                    let tier = events_tier(stem, permissions)
                        .filter(|_| served_stem)
                        .ok_or("grants_events_unknown_stem")?;
                    if tier > grant.tier {
                        return Err("grants_tier_too_high");
                    }
                    continue;
                }
                if needing.any(|p| p.tier > grant.tier) {
                    return Err("grants_tier_too_high");
                }
            }
            permission::check_subscribes(
                grant.permissions,
                grant.capabilities,
                grant.subscribes,
                permissions,
            )?;
            entries.push((grant.plugin, sdk_tier(grant.tier), grant.permissions));
        }
        assert_eq!(entries.len(), grants.len());
        let table = Self::build(&entries, &served, permissions)?;
        if table
            .kinds
            .values()
            .any(|by_kind| by_kind.values().any(Option::is_none))
        {
            return Err("grants_kind_two_stems");
        }
        Ok(table)
    }

    /// Builds the table with no permission table check, for tests only; the engine builds
    /// through [`Grants::from_table`]. Input: per plugin its id, tier and granted
    /// permissions. Output: as the shared checks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new(entries: &[(&'static str, Tier, &[&'static str])]) -> Result<Self, &'static str> {
        Self::build(entries, &[], &[])
    }

    /// Builds the table with served stems and no permission table check, for tests only.
    /// Inputs: per plugin its id, tier and granted permissions; the (stem, plugin) pairs
    /// served; the capabilities each stem holds. Output: as the shared checks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new_serving(
        entries: &[(&'static str, Tier, &[&'static str])],
        served: &[(&'static str, &'static str)],
        permissions: &[Permission],
    ) -> Result<Self, &'static str> {
        Self::build(entries, served, permissions)
    }

    /// The checks every table passes. Inputs: per plugin its id, tier and granted
    /// permissions; the (stem, plugin) pairs served; the capabilities each stem holds.
    /// Output: the table, or `grants_duplicate_plugin`, `grants_duplicate_permission`,
    /// `grants_kernel_tier` (a plugin is never a kernel module), `grants_too_many`, or a
    /// refusal of [`Grants::serve_stems`].
    fn build(
        entries: &[(&'static str, Tier, &[&'static str])],
        served: &[(&'static str, &'static str)],
        permissions: &[Permission],
    ) -> Result<Self, &'static str> {
        if entries.len() > PLUGINS_MAX {
            return Err("grants_too_many");
        }
        let mut by_plugin = BTreeMap::new();
        for (plugin, tier, permissions) in entries {
            if *tier == Tier::Kernel {
                return Err("grants_kernel_tier");
            }
            if permissions.len() > PERMISSIONS_MAX {
                return Err("grants_too_many");
            }
            let mut held = BTreeSet::new();
            for permission in *permissions {
                if !held.insert(*permission) {
                    return Err("grants_duplicate_permission");
                }
            }
            if by_plugin.insert(*plugin, (*tier, held)).is_some() {
                return Err("grants_duplicate_plugin");
            }
        }
        assert_eq!(by_plugin.len(), entries.len());
        let served = Self::serve_stems(&by_plugin, served, permissions)?;
        let kinds = kind_stems(&served, permissions);
        Ok(Self {
            by_plugin,
            served,
            kinds,
        })
    }

    /// Checks the served stems and maps each to its provider. A stem is served by one known
    /// plugin, holds at least one capability, none of tier kernel, and none below the
    /// provider's tier, and no emitted Kind that with the provider's id passes the 56 bytes
    /// a stored `plugin.<id>.<Kind>` leaves; a plugin serves at most [`SERVED_STEMS_MAX`]
    /// stems. Inputs: the plugins, the (stem, plugin) pairs and the capabilities. Output:
    /// the map, or `grants_too_many`, `grants_provider_unknown`, `grants_served_twice`,
    /// `grants_serves_unknown`, `grants_serves_kernel`, `grants_provider_tier` or
    /// `grants_emit_kind_too_long`.
    fn serve_stems(
        by_plugin: &BTreeMap<&'static str, (Tier, BTreeSet<&'static str>)>,
        served: &[(&'static str, &'static str)],
        permissions: &[Permission],
    ) -> Result<BTreeMap<&'static str, &'static str>, &'static str> {
        if served.len() > PLUGINS_MAX * SERVED_STEMS_MAX {
            return Err("grants_too_many");
        }
        let mut map = BTreeMap::new();
        let mut per_plugin: BTreeMap<&'static str, usize> = BTreeMap::new();
        for (stem, plugin) in served {
            let Some((tier, _)) = by_plugin.get(plugin) else {
                return Err("grants_provider_unknown");
            };
            if map.insert(*stem, *plugin).is_some() {
                return Err("grants_served_twice");
            }
            let mut held = permissions
                .iter()
                .filter(|p| p.name.split_once('.').map(|(s, _)| s) == Some(*stem))
                .peekable();
            if held.peek().is_none() {
                return Err("grants_serves_unknown");
            }
            for capability in held {
                let capability_tier = sdk_tier(capability.tier);
                if capability_tier == Tier::Kernel {
                    return Err("grants_serves_kernel");
                }
                if *tier > capability_tier {
                    return Err("grants_provider_tier");
                }
                if capability.emits.iter().any(|kind| {
                    plugin.len() + kind.len()
                        > kernel_plugin_host::manifest::PLUGIN_ID_KIND_BYTES_MAX
                }) {
                    return Err("grants_emit_kind_too_long");
                }
            }
            let count = per_plugin.entry(*plugin).or_insert(0);
            *count += 1;
            if *count > SERVED_STEMS_MAX {
                return Err("grants_too_many");
            }
        }
        assert_eq!(map.len(), served.len());
        Ok(map)
    }

    /// The tier and permissions of one plugin. Input: the plugin id.
    /// Output: its tier and permissions, or `None` for a plugin the table does not hold.
    pub(crate) fn of(&self, plugin: &str) -> Option<&(Tier, BTreeSet<&'static str>)> {
        self.by_plugin.get(plugin)
    }

    /// The stems whose plugin event kinds a plugin may read: the stems it serves and each
    /// stem whose `<stem>.events` it holds, sorted. Input: the plugin id. Output: the stems,
    /// none for a plugin the table does not hold.
    pub fn event_stems(&self, plugin: &str) -> Vec<&'static str> {
        let Some((_, held)) = self.by_plugin.get(plugin) else {
            return Vec::new();
        };
        let mut stems: BTreeSet<&'static str> = self
            .served
            .iter()
            .filter(|(_, provider)| **provider == plugin)
            .map(|(stem, _)| *stem)
            .collect();
        stems.extend(
            held.iter()
                .filter_map(|held| held.strip_suffix(EVENTS_SUFFIX)),
        );
        assert!(stems.len() <= SERVED_STEMS_MAX + PERMISSIONS_MAX);
        stems.into_iter().collect()
    }

    /// The plugin that serves a capability stem. Input: the stem. Output: its provider's
    /// id, or `None` for a stem no plugin serves.
    pub fn provider_of(&self, stem: &str) -> Option<&'static str> {
        self.served.get(stem).copied()
    }

    /// The provider id a stem's events are stored under. Input: the stem. Output: the
    /// serving plugin's id, the stem itself for a host stem that emits, or `None`.
    pub fn event_source(&self, stem: &str) -> Option<&'static str> {
        let host = HOST_EVENT_STEMS.iter().copied().find(|host| *host == stem);
        self.provider_of(stem).or(host)
    }

    /// The served stem of a provider that emits a Kind. Inputs: the provider id and the
    /// bare Kind. Output: the stem, or `None` when none of the provider's stems emits the
    /// Kind or two or more do.
    pub fn stem_of_kind(&self, provider: &str, kind: &str) -> Option<&'static str> {
        self.kinds.get(provider)?.get(kind).copied().flatten()
    }

    /// Whether a plugin may read one stem's plugin event kinds: it serves the stem, or it
    /// holds `<stem>.events`. The same answer as [`Grants::event_stems`] holding the stem,
    /// with no allocation, for a check run once per delivered record. Inputs: the plugin
    /// id and the stem. Output: the answer, false for a plugin the table does not hold.
    pub fn reads_events(&self, plugin: &str, stem: &str) -> bool {
        let Some((_, held)) = self.by_plugin.get(plugin) else {
            return false;
        };
        self.provider_of(stem) == Some(plugin)
            || held
                .iter()
                .any(|held| held.strip_suffix(EVENTS_SUFFIX) == Some(stem))
    }
}
