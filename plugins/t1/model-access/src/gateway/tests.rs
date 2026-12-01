use super::{
    Choose, GatewayFailure, Health, Member, Policy, Probe, Quota, Reading, State, choose,
    initial_eligible,
};
use alloc::collections::BTreeSet;
use alloc::string::String;

/// A connection read before any health observation: unknown health and quota, no
/// cooldown, no reading and no capabilities.
struct Unread;

impl Reading for Unread {
    fn state(&self) -> State<'_> {
        State {
            health: Health::Unknown,
            quota: Quota::Unknown,
            cooldown_until_ms: None,
            observed_at_ms: None,
            capabilities: &[],
        }
    }
}

/// An initial attempt on a connection whose readiness is not known yet refuses a
/// capability it cannot confirm, both through the check and through the member choice,
/// and still allows an attempt that needs none. Output: none.
#[test]
fn an_initial_attempt_that_needs_a_capability_is_refused_not_a_panic() {
    let needed = [String::from("vision")];
    let state = Unread.state();
    assert_eq!(
        initial_eligible(&state, &needed, Policy::BoundedAttempt, 10),
        Err(GatewayFailure::CapabilityUnavailable)
    );
    assert_eq!(
        initial_eligible(&state, &[], Policy::BoundedAttempt, 10),
        Ok(())
    );
    let members = [Member {
        account: &"acct-a",
        model: &"model",
        harness: &"harness",
        protocol: &"protocol",
    }];
    let previous = BTreeSet::new();
    let read = |_| Ok::<_, GatewayFailure>(Probe::Read(Unread));
    assert_eq!(
        choose(&initial(&members, &previous, &needed), read).map(|choice| choice.member),
        Err(GatewayFailure::CapabilityUnavailable)
    );
    assert_eq!(
        choose(&initial(&members, &previous, &[]), read)
            .map(|choice| (choice.member, choice.readiness_unknown)),
        Ok((0, true))
    );
}

/// The facts of an initial attempt on `acct-a` with every fallback allowed and no strict
/// pool. Inputs: the members, the earlier accounts and the capabilities asked for.
/// Output: the facts.
fn initial<'a>(
    members: &'a [Member<'a, &'static str, &'static str>],
    previous: &'a BTreeSet<&'static str>,
    required: &'a [String],
) -> Choose<'a, &'static str, &'static str> {
    Choose {
        members,
        account: &"acct-a",
        previous,
        fallback: [true; 4],
        strict: [false; 2],
        initial: true,
        required,
        now_ms: 10,
    }
}
