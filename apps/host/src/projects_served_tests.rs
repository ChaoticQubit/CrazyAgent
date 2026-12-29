use bus_gateway::{Confirmed, Confirms, Gateway, Grants, Refusals, Switches};
use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, CONFIRMED, PERMISSIONS};
use kernel_plugin_host::permission::{BundledGrant, Tier};
use sdk::generated::projects::{self, CardPage, ProjectCard, ProjectPage, ProjectView};
use sdk::{Capability, Refusal};
use sdk_host::{Bound, Providers};
use std::cell::RefCell;

use crate::generated_served::served::served;
use crate::projects_ns_tests::{TestStorage, record};

/// The plugin under test, the one that serves `projects.*`.
pub(crate) const PLUGIN: &str = "projects";

/// A plugin holding every `projects.*` permission the caller of these verbs needs.
pub(crate) const READER: &str = "reader";

/// A plugin holding nothing.
pub(crate) const BARE: &str = "bare";

/// The permissions the reader holds.
const READER_HOLDS: &[&str] = &[
    "projects.read",
    "projects.write",
    "projects.remove",
    "projects.move",
];

/// The refusals a row saw, one capability name each.
#[derive(Default)]
pub(crate) struct Recorded(pub(crate) RefCell<Vec<&'static str>>);

impl Refusals for Recorded {
    fn refused(&self, _: &'static str, capability: &Capability, _: &Refusal) {
        self.0.borrow_mut().push(capability.name);
    }
}

/// Switches with only the projects plugin turned off.
pub(crate) struct ProjectsOff;

impl Switches for ProjectsOff {
    fn is_on(&self, plugin: &str) -> bool {
        plugin != PLUGIN
    }
}

/// The grants the rows run under: the bundled projects plugin exactly as it ships, a
/// reader and a bare plugin. Output: the grant table.
pub(crate) fn grants() -> Grants {
    let shipped = *BUNDLED_GRANTS
        .iter()
        .find(|grant| grant.plugin == PLUGIN)
        .expect("the projects plugin is bundled");
    let plain = |plugin, permissions| BundledGrant {
        plugin,
        tier: Tier::T1,
        permissions,
        essential: false,
        capabilities: &[],
        subscribes: &[],
    };
    Grants::from_table(
        &[
            shipped,
            plain(READER, READER_HOLDS),
            plain("settings-ui", READER_HOLDS),
            plain(BARE, &[]),
        ],
        &PERMISSIONS,
    )
    .expect("the test grants build")
}

/// Runs one call as a plugin through the real gateway and the generated serving host, with
/// the row's providers. Inputs: the providers, the switches, the sink, the caller and the
/// call. Output: the call's answer.
pub(crate) fn served_call<T>(
    providers: &Providers<'_>,
    switches: &dyn Switches,
    refusals: &dyn Refusals,
    caller: &'static str,
    call: impl FnOnce(&dyn sdk::Host) -> T,
) -> T {
    let grants = grants();
    let gateway = bus_gateway::Gateway::new(&grants, refusals, switches);
    let served = served();
    let host = Bound::serving(gateway.bind(caller), providers, &served);
    call(&host)
}

/// The proof of one owner click, minted and spent through the host's confirm table. Input: a
/// capability the owner confirms. Output: the proof a gateway takes.
pub(crate) fn owner_confirmed(capability: &str) -> Confirmed {
    let mut table = Confirms::new();
    table
        .mint(b"token", b"session", capability, b"input", 1)
        .expect("the capability is the owner's to confirm");
    table
        .spend(b"token", b"session", capability, b"input", 2)
        .expect("the fresh token spends")
}

/// The gateway holding the owner's proof when the capability needs one. Inputs: the gateway
/// and the capability. Output: the gateway.
pub(crate) fn as_owner<'a>(gateway: Gateway<'a>, capability: &str) -> Gateway<'a> {
    match CONFIRMED.contains(&capability) {
        true => gateway.confirming(owner_confirmed(capability)),
        false => gateway,
    }
}

/// [`served_call`] of a call the owner confirmed.
pub(crate) fn served_owner_call<T>(
    providers: &Providers<'_>,
    switches: &dyn Switches,
    refusals: &dyn Refusals,
    caller: &'static str,
    capability: &str,
    call: impl FnOnce(&dyn sdk::Host) -> T,
) -> T {
    let grants = grants();
    let gateway = as_owner(Gateway::new(&grants, refusals, switches), capability);
    let served = served();
    let host = Bound::serving(gateway.bind(caller), providers, &served);
    call(&host)
}

/// The providers of a row that only reads and writes the namespace. Input: the store.
/// Output: the providers.
fn storage_only(test: &TestStorage) -> Providers<'_> {
    Providers {
        storage: test,
        ..Providers::NONE
    }
}

/// Calls `projects.list` as one plugin. Inputs: the store, the switches, the sink, the
/// caller, the id to read past and the page size. Output: the served page or the refusal.
fn list(
    test: &TestStorage,
    switches: &dyn Switches,
    refusals: &Recorded,
    caller: &'static str,
    after: Option<&str>,
    limit: u16,
) -> Result<ProjectPage, Refusal> {
    served_call(&storage_only(test), switches, refusals, caller, |host| {
        projects::list(host, after.map(str::to_owned), limit)
    })
}

#[test]
fn list_serves_the_namespace_heads_page_by_page() {
    let test = TestStorage::new();
    let refusals = Recorded::default();
    for index in 0..33 {
        let id = format!("p{index:03}");
        test.put_record(&format!("p/{id}"), &record(&id, "Name", index));
    }
    let first = list(&test, &bus_gateway::AllOn, &refusals, READER, None, 32).unwrap();
    assert!(first.more);
    assert_eq!(first.items.len(), 32);
    assert_eq!(
        first.items[0],
        ProjectView {
            id: "p000".to_owned(),
            name: "Name".to_owned(),
            repository_count: 0,
        }
    );
    let second = list(
        &test,
        &bus_gateway::AllOn,
        &refusals,
        READER,
        Some("p031"),
        32,
    )
    .unwrap();
    assert!(!second.more);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].id, "p032");
    assert_eq!(test.put_calls.get(), 0);
}

#[test]
fn list_refuses_a_caller_without_projects_read() {
    let test = TestStorage::new();
    let refusals = Recorded::default();
    assert_eq!(
        list(&test, &bus_gateway::AllOn, &refusals, BARE, None, 32),
        Err(Refusal::NotGranted {
            capability: "projects.list",
            needs: "projects.read",
        })
    );
    assert_eq!(test.keys_calls.get(), 0);
    assert_eq!(*refusals.0.borrow(), ["projects.list"]);
}

#[test]
fn list_of_a_switched_off_projects_plugin_reads_no_storage() {
    let test = TestStorage::new();
    let refusals = Recorded::default();
    assert_eq!(
        list(&test, &ProjectsOff, &refusals, READER, None, 32),
        Err(Refusal::Failed {
            code: "capability_provider_off".to_owned(),
        })
    );
    assert_eq!(test.keys_calls.get(), 0);
}

/// Calls `projects.cards` as one plugin. Inputs: as `list`. Output: the served page or the
/// refusal.
fn cards(
    test: &TestStorage,
    refusals: &Recorded,
    caller: &'static str,
    after: Option<&str>,
    limit: u16,
) -> Result<CardPage, Refusal> {
    served_call(
        &storage_only(test),
        &bus_gateway::AllOn,
        refusals,
        caller,
        |host| projects::cards(host, after.map(str::to_owned), limit),
    )
}

#[test]
fn cards_carry_the_id_and_name_of_each_head_page_by_page() {
    let test = TestStorage::new();
    let refusals = Recorded::default();
    for index in 0..33 {
        test.seed(index);
    }
    let first = cards(&test, &refusals, READER, None, 32).unwrap();
    assert!(first.more);
    assert_eq!(first.cards.len(), 32);
    assert_eq!(
        first.cards[1],
        ProjectCard {
            id: "p001".to_owned(),
            name: "Project 1".to_owned(),
            folder: "Project 1".to_owned(),
        }
    );
    let second = cards(&test, &refusals, READER, Some("p031"), 32).unwrap();
    assert!(!second.more);
    assert_eq!(second.cards.len(), 1);
    assert_eq!(test.put_calls.get(), 0);
}

#[test]
fn cards_refuse_a_caller_without_projects_read_and_a_size_out_of_bounds() {
    let test = TestStorage::new();
    let refusals = Recorded::default();
    assert_eq!(
        cards(&test, &refusals, BARE, None, 32),
        Err(Refusal::NotGranted {
            capability: "projects.cards",
            needs: "projects.read",
        })
    );
    for limit in [0, 33] {
        assert_eq!(
            cards(&test, &refusals, READER, None, limit),
            Err(Refusal::Rejected {
                code: "owner_page_limit".to_owned(),
            })
        );
    }
    assert_eq!(test.keys_calls.get(), 0);
}
