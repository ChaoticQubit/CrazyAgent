use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};
use kernel_plugin_host::permission::{self, BundledGrant, Permission};

use super::*;
use crate::grants::sdk_tier;

/// A one-capability permission table: `x.use` needs `x.use` at the given tier and emits
/// nothing. Input: the tier. Output: the table.
fn table(tier: permission::Tier) -> [Permission; 1] {
    [Permission {
        name: "x.use",
        tier,
        needs: "x.use",
        emits: &[],
    }]
}

/// One bundled grant of the given permissions to plugin `p`. Inputs: the plugin's tier and
/// its permissions. Output: the grant.
fn grant(tier: permission::Tier, permissions: &'static [&'static str]) -> [BundledGrant; 1] {
    [BundledGrant {
        plugin: "p",
        tier,
        permissions,
        essential: false,
        capabilities: &[],
        subscribes: &[],
    }]
}

/// A table of one plugin-tier `echo.ping` at the given tier and one kernel `core.run`.
/// Input: the tier of `echo.ping`. Output: the table.
fn served_table(tier: permission::Tier) -> [Permission; 2] {
    [
        Permission {
            name: "echo.ping",
            tier,
            needs: "echo.call",
            emits: &[],
        },
        Permission {
            name: "core.run",
            tier: permission::Tier::Kernel,
            needs: "core.run",
            emits: &[],
        },
    ]
}

/// One bundled grant serving stems. Inputs: the plugin id, its tier and the stems.
/// Output: the grant.
fn serving(
    plugin: &'static str,
    tier: permission::Tier,
    capabilities: &'static [&'static str],
) -> BundledGrant {
    BundledGrant {
        plugin,
        tier,
        permissions: &[],
        essential: false,
        capabilities,
        subscribes: &[],
    }
}

#[test]
fn every_plugin_host_tier_maps_to_the_sdk_tier_in_order() {
    let tiers = [
        permission::Tier::Kernel,
        permission::Tier::T1,
        permission::Tier::T2,
        permission::Tier::T3,
    ];
    let mapped: Vec<sdk::Tier> = tiers.iter().map(|tier| sdk_tier(*tier)).collect();
    assert_eq!(
        mapped,
        [
            sdk::Tier::Kernel,
            sdk::Tier::T1,
            sdk::Tier::T2,
            sdk::Tier::T3
        ]
    );
    for pair in tiers.windows(2) {
        assert!(pair[0] < pair[1]);
        assert!(sdk_tier(pair[0]) < sdk_tier(pair[1]));
    }
}

#[test]
fn a_grant_outside_the_table_is_refused() {
    let table = table(permission::Tier::Kernel);
    assert_eq!(
        Grants::from_table(&grant(permission::Tier::T2, &["y.use"]), &table),
        Err("grants_unknown_permission")
    );
    assert!(Grants::from_table(&grant(permission::Tier::T2, &["x.use"]), &table).is_ok());
}

#[test]
fn a_capability_tier_comes_from_the_table() {
    let wanted = grant(permission::Tier::T2, &["x.use"]);
    assert!(Grants::from_table(&wanted, &table(permission::Tier::T2)).is_ok());
    assert_eq!(
        Grants::from_table(&wanted, &table(permission::Tier::T3)),
        Err("grants_tier_too_high")
    );
    let shared = [
        Permission {
            name: "x.low",
            tier: permission::Tier::T1,
            needs: "x.use",
            emits: &[],
        },
        Permission {
            name: "x.high",
            tier: permission::Tier::T3,
            needs: "x.use",
            emits: &[],
        },
    ];
    assert_eq!(
        Grants::from_table(&wanted, &shared),
        Err("grants_tier_too_high")
    );
}

#[test]
fn from_table_refuses_an_unknown_permission_and_a_tier_mismatch() {
    let unknown = Grants::from_table(
        &grant(permission::Tier::T1, &["x.other"]),
        &table(permission::Tier::Kernel),
    );
    assert_eq!(unknown, Err("grants_unknown_permission"));
    let mismatch = Grants::from_table(
        &grant(permission::Tier::T1, &["x.use"]),
        &table(permission::Tier::T2),
    );
    assert_eq!(mismatch, Err("grants_tier_too_high"));
    let kernel = Grants::from_table(
        &grant(permission::Tier::Kernel, &[]),
        &table(permission::Tier::Kernel),
    );
    assert_eq!(kernel, Err("grants_kernel_tier"));
    let built = Grants::from_table(
        &grant(permission::Tier::T2, &["x.use"]),
        &table(permission::Tier::T1),
    )
    .unwrap();
    assert_eq!(built.of("p").map(|(tier, _)| *tier), Some(sdk::Tier::T2));
    assert!(built.of("p").unwrap().1.contains("x.use"));
}

#[test]
fn the_bundled_tables_build_a_grant_table() {
    let grants = Grants::from_table(&BUNDLED_GRANTS, &PERMISSIONS).unwrap();
    for bundled in &BUNDLED_GRANTS {
        let (tier, held) = grants.of(bundled.plugin).unwrap();
        assert_eq!(*tier, sdk_tier(bundled.tier));
        assert_eq!(held.len(), bundled.permissions.len());
    }
}

#[test]
fn the_unchecked_constructor_is_test_only() {
    for manifest in [
        include_str!("../../../../apps/host/Cargo.toml"),
        include_str!("../../../sdk/host/Cargo.toml"),
    ] {
        let mut table = "";
        let mut normal = Vec::new();
        for line in manifest.lines() {
            if line.starts_with('[') {
                table = line;
            }
            if line.starts_with("crazyagent-bus-gateway") {
                normal.push((table, line.contains("test-support")));
            }
        }
        assert_eq!(
            normal,
            [("[dependencies]", false), ("[dev-dependencies]", true)]
        );
    }
    let source = include_str!("grants.rs");
    let gate = "#[cfg(any(test, feature = \"test-support\"))]\n    pub fn new(";
    assert_eq!(source.matches("pub fn new(").count(), 1);
    assert!(source.contains(gate), "Grants::new carries the test gate");
    let own = include_str!("../Cargo.toml");
    assert!(own.contains("[features]\ntest-support = []\n"));
}

#[test]
fn from_table_maps_each_served_stem_to_its_provider() {
    let table = served_table(permission::Tier::T2);
    let built = Grants::from_table(&[serving("p", permission::Tier::T1, &["echo"])], &table)
        .expect("the served table builds");
    assert_eq!(built.provider_of("echo"), Some("p"));
    assert_eq!(built.provider_of("core"), None);
    let none = Grants::from_table(&grant(permission::Tier::T2, &[]), &table)
        .expect("a table that serves nothing builds");
    assert_eq!(none.provider_of("echo"), None);
}

#[test]
fn from_table_refuses_each_served_stem_fault() {
    let table = served_table(permission::Tier::T1);
    let t1 = permission::Tier::T1;
    let cases: [(&[BundledGrant], &str); 4] = [
        (
            &[serving("p", t1, &["echo"]), serving("q", t1, &["echo"])],
            "grants_served_twice",
        ),
        (&[serving("p", t1, &["ghost"])], "grants_serves_unknown"),
        (&[serving("p", t1, &["core"])], "grants_serves_kernel"),
        (
            &[serving("p", permission::Tier::T2, &["echo"])],
            "grants_provider_tier",
        ),
    ];
    for (grants, code) in cases {
        assert_eq!(Grants::from_table(grants, &table).map(|_| ()), Err(code));
    }
}

/// A table where stem `note` has a t3 capability that emits and a t1 one that does not,
/// and stem `quiet` holds one t3 capability that emits nothing. Output: the table.
fn events_table() -> [Permission; 3] {
    [
        Permission {
            name: "note.write",
            tier: permission::Tier::T3,
            needs: "note.call",
            emits: &["NoteWritten"],
        },
        Permission {
            name: "note.read",
            tier: permission::Tier::T1,
            needs: "note.read",
            emits: &[],
        },
        Permission {
            name: "quiet.ping",
            tier: permission::Tier::T3,
            needs: "quiet.call",
            emits: &[],
        },
    ]
}

/// A bundled grant of permissions to a plugin serving nothing. Inputs: the id, the tier
/// and the permissions. Output: the grant.
fn holding(
    plugin: &'static str,
    tier: permission::Tier,
    permissions: &'static [&'static str],
) -> BundledGrant {
    BundledGrant {
        plugin,
        tier,
        permissions,
        essential: false,
        capabilities: &[],
        subscribes: &[],
    }
}

#[test]
fn own_stem_kinds_need_only_events_read() {
    let table = events_table();
    let built = Grants::from_table(
        &[
            serving("p", permission::Tier::T1, &["note"]),
            serving("q", permission::Tier::T1, &["quiet"]),
        ],
        &table,
    )
    .expect("the table builds");
    assert_eq!(built.event_stems("p"), ["note"]);
    assert_eq!(built.event_stems("q"), ["quiet"]);
}

#[test]
fn another_stems_kinds_need_its_dot_events() {
    let table = events_table();
    let t1 = permission::Tier::T1;
    let t3 = permission::Tier::T3;
    let without = Grants::from_table(
        &[
            serving("p", t1, &["note"]),
            holding("r", t3, &["note.call"]),
        ],
        &table,
    )
    .expect("the table builds");
    assert!(without.event_stems("r").is_empty());
    let with = Grants::from_table(
        &[
            serving("p", t1, &["note"]),
            holding("r", t3, &["note.events"]),
        ],
        &table,
    )
    .expect("the table builds");
    assert_eq!(with.event_stems("r"), ["note"]);
}

#[test]
fn event_stems_lists_served_stems_and_granted_events_stems_only() {
    let table = events_table();
    let t1 = permission::Tier::T1;
    let t3 = permission::Tier::T3;
    let built = Grants::from_table(
        &[
            serving("p", t1, &["note"]),
            serving("q", t1, &["quiet"]),
            holding("r", t3, &["note.events", "note.call", "quiet.call"]),
        ],
        &table,
    )
    .expect("the table builds");
    assert_eq!(built.event_stems("r"), ["note"]);
    assert!(built.event_stems("ghost").is_empty());
}

#[test]
fn a_stem_with_a_t3_emitter_and_a_t1_non_emitter_refuses_a_t1_plugin_its_events_grants_tier_too_high()
 {
    let table = events_table();
    let t1 = permission::Tier::T1;
    let t3 = permission::Tier::T3;
    let refused = [
        serving("p", t1, &["note"]),
        holding("r", t1, &["note.events"]),
    ];
    assert_eq!(
        Grants::from_table(&refused, &table).map(|_| ()),
        Err("grants_tier_too_high")
    );
    let held = [
        serving("p", t1, &["note"]),
        holding("r", t3, &["note.events"]),
    ];
    assert_eq!(
        Grants::from_table(&held, &table).map(|built| built.event_stems("r")),
        Ok(vec!["note"])
    );
}

#[test]
fn an_events_permission_for_an_unserved_or_silent_stem_is_refused() {
    let table = events_table();
    let t1 = permission::Tier::T1;
    for wanted in [&["quiet.events"][..], &["ghost.events"][..]] {
        let grants = [
            serving("p", t1, &["note"]),
            serving("q", t1, &["quiet"]),
            holding("r", t1, wanted),
        ];
        assert_eq!(
            Grants::from_table(&grants, &table).map(|_| ()),
            Err("grants_events_unknown_stem"),
            "{wanted:?}"
        );
    }
}

#[test]
fn reads_events_agrees_with_event_stems() {
    let table = events_table();
    let t1 = permission::Tier::T1;
    let t3 = permission::Tier::T3;
    let built = Grants::from_table(
        &[
            serving("p", t1, &["note"]),
            holding("r", t3, &["note.events"]),
            holding("q", t3, &["note.call"]),
        ],
        &table,
    )
    .expect("the table builds");
    for plugin in ["p", "r", "q", "absent"] {
        for stem in ["note", "quiet", "absent"] {
            assert_eq!(
                built.reads_events(plugin, stem),
                built.event_stems(plugin).contains(&stem),
                "{plugin} {stem}"
            );
        }
    }
    assert!(built.reads_events("p", "note") && built.reads_events("r", "note"));
    assert!(!built.reads_events("q", "note"));
}

/// A bundled grant of permissions and subscriptions to a plugin serving nothing. Inputs:
/// the id, the permissions and the subscriptions. Output: the grant, tier t3.
fn subscribing(
    plugin: &'static str,
    permissions: &'static [&'static str],
    subscribes: &'static [&'static str],
) -> BundledGrant {
    BundledGrant {
        subscribes,
        ..holding(plugin, permission::Tier::T3, permissions)
    }
}

#[test]
fn a_subscription_outside_the_grants_is_refused_at_load() {
    let table = events_table();
    let provider = serving("p", permission::Tier::T1, &["note", "quiet"]);
    let granted = [
        provider,
        subscribing("r", &["note.events"], &["note.NoteWritten"]),
    ];
    assert!(Grants::from_table(&granted, &table).is_ok());
    let own = [BundledGrant {
        subscribes: &["note.NoteWritten"],
        ..provider
    }];
    assert!(Grants::from_table(&own, &table).is_ok());
    let cases: [(&[BundledGrant], &str); 4] = [
        (
            &[
                provider,
                subscribing("r", &["note.call"], &["note.NoteWritten"]),
            ],
            "subscribes_stem_not_granted",
        ),
        (
            &[provider, subscribing("r", &[], &["note.NoteWritten"])],
            "subscribes_stem_not_granted",
        ),
        (
            &[
                provider,
                subscribing("r", &["note.events"], &["note.NoteRead"]),
            ],
            "subscribes_kind_not_emitted",
        ),
        (
            &[BundledGrant {
                subscribes: &["quiet.Ping"],
                ..provider
            }],
            "subscribes_kind_not_emitted",
        ),
    ];
    for (grants, code) in cases {
        assert_eq!(
            Grants::from_table(grants, &table).map(|_| ()),
            Err(code),
            "{code}"
        );
    }
}

#[test]
fn a_provider_whose_two_stems_emit_one_kind_is_refused_at_load() {
    let table = [
        Permission {
            name: "note.write",
            tier: permission::Tier::T1,
            needs: "note.call",
            emits: &["NoteWritten"],
        },
        Permission {
            name: "memo.write",
            tier: permission::Tier::T1,
            needs: "memo.call",
            emits: &["NoteWritten"],
        },
    ];
    let apart = [
        serving("p", permission::Tier::T1, &["note"]),
        serving("q", permission::Tier::T1, &["memo"]),
    ];
    assert!(Grants::from_table(&apart, &table).is_ok());
    let both = [serving("p", permission::Tier::T1, &["note", "memo"])];
    assert_eq!(
        Grants::from_table(&both, &table).map(|_| ()),
        Err("grants_kind_two_stems")
    );
}
