use crate::{
    AllOn, CONFIRM_LIMIT, CONFIRM_NOT_GUARDED, CONFIRM_REFUSED, CONFIRM_TOKENS_MAX, CONFIRM_TTL_MS,
    Confirms, Gateway, Grants, Refusals,
};
use sdk::generated::workflow;
use sdk::{Capability, Refusal};

const AT: u64 = 1_000;
const CAP: &str = "workflow.cancel";
const INPUT: &[u8] = br#"{"run":1}"#;
const SESSION: &[u8] = b"session-a";

fn minted() -> Confirms {
    let mut table = Confirms::new();
    table.mint(b"t", SESSION, CAP, INPUT, AT).unwrap();
    table
}

#[test]
fn a_token_spends_once_for_its_own_binding() {
    let mut table = minted();
    assert!(table.spend(b"t", SESSION, CAP, INPUT, AT).is_ok());
    assert_eq!(
        table.spend(b"t", SESSION, CAP, INPUT, AT).err(),
        Some(CONFIRM_REFUSED)
    );
}

#[test]
fn a_token_bound_elsewhere_is_refused_and_used_up() {
    let other: [(&[u8], &str, &[u8]); 3] = [
        (b"session-b", CAP, INPUT),
        (SESSION, "workflow.start", INPUT),
        (SESSION, CAP, br#"{"run":2}"#),
    ];
    for (session, capability, input) in other {
        let mut table = minted();
        assert_eq!(
            table.spend(b"t", session, capability, input, AT).err(),
            Some(CONFIRM_REFUSED)
        );
        assert!(table.spend(b"t", SESSION, CAP, INPUT, AT).is_err());
    }
}

#[test]
fn a_token_expires_and_an_unknown_one_is_refused() {
    let mut table = minted();
    assert!(table.spend(b"u", SESSION, CAP, INPUT, AT).is_err());
    assert!(
        table
            .spend(b"t", SESSION, CAP, INPUT, AT + CONFIRM_TTL_MS)
            .is_err()
    );
}

#[test]
fn only_a_guarded_capability_mints_and_a_full_table_refuses() {
    let mut table = Confirms::new();
    assert_eq!(
        table.mint(b"t", SESSION, "storage.put", INPUT, AT),
        Err(CONFIRM_NOT_GUARDED)
    );
    for token in 0..CONFIRM_TOKENS_MAX {
        table.mint(&[token as u8], SESSION, CAP, INPUT, AT).unwrap();
    }
    assert_eq!(
        table.mint(b"x", SESSION, CAP, INPUT, AT),
        Err(CONFIRM_LIMIT)
    );
    assert!(table.spend(&[0], SESSION, CAP, INPUT, AT).is_ok());
    table.drop_session(SESSION);
    assert!(table.spend(&[1], SESSION, CAP, INPUT, AT).is_err());
}

struct Quiet;

impl Refusals for Quiet {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {}
}

fn needs_owner(result: Result<(), Refusal>) -> bool {
    matches!(result, Err(Refusal::Failed { code }) if code == "capability_needs_owner")
}

#[test]
fn a_confirmation_passes_one_top_level_call_and_never_a_served_hop() {
    let grants = Grants::new(&[]).unwrap();
    let mut table = Confirms::new();
    table.mint(b"t", SESSION, CAP, INPUT, AT).unwrap();
    let confirmed = table.spend(b"t", SESSION, CAP, INPUT, AT).unwrap();
    let gateway = Gateway::new(&grants, &Quiet, &AllOn).confirming(confirmed);
    assert!(needs_owner(gateway.owner_passes(&workflow::CANCEL, 1)));
    assert!(needs_owner(gateway.owner_passes(&workflow::START, 0)));
    assert!(gateway.owner_passes(&workflow::CANCEL, 0).is_ok());
    assert!(needs_owner(gateway.owner_passes(&workflow::CANCEL, 0)));
}
