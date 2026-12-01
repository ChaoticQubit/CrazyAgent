use std::cell::{Cell, RefCell};

use kernel_plugin_host::permission::{self, ENGINE_PLUGIN_KINDS, Permission};
use sdk::{Capability, EMIT_BODY_BYTES_MAX, Refusal, Tier};

use super::*;

/// The served capability that emits `NoteWritten`.
const WRITE: Capability = Capability {
    name: "note.write",
    tier: Tier::T1,
    needs: "note.call",
    emits: &["NoteWritten"],
};

/// A sibling capability of the same stem that emits `NoteCleared`.
const CLEAR: Capability = Capability {
    name: "note.clear",
    tier: Tier::T1,
    needs: "note.call",
    emits: &["NoteCleared"],
};

/// A capability of the same stem that emits nothing.
const PEEK: Capability = Capability {
    name: "note.peek",
    tier: Tier::T1,
    needs: "note.call",
    emits: &[],
};

/// A capability of a second served stem, so a provider can serve a call one hop deeper.
const TICK: Capability = Capability {
    name: "tick.count",
    tier: Tier::T1,
    needs: "note.call",
    emits: &["TickCounted"],
};

/// A hand-built capability that declares every engine-owned `Plugins` kind, as a bypass
/// of capgen would.
const FORGED: Capability = Capability {
    name: "note.forge",
    tier: Tier::T1,
    needs: "note.call",
    emits: &ENGINE_PLUGIN_KINDS,
};

/// The permission table of the rows: one entry per capability above.
const TABLE: [Permission; 5] = [
    Permission {
        name: "note.write",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &["NoteWritten"],
    },
    Permission {
        name: "note.clear",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &["NoteCleared"],
    },
    Permission {
        name: "note.peek",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &[],
    },
    Permission {
        name: "note.forge",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &[],
    },
    Permission {
        name: "tick.count",
        tier: permission::Tier::T1,
        needs: "note.call",
        emits: &["TickCounted"],
    },
];

/// The refusal sink of the rows: counts what reaches it.
#[derive(Default)]
struct Seen {
    refused: Cell<usize>,
}

impl Refusals for Seen {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {
        self.refused.set(self.refused.get() + 1);
    }
}

/// The events a sink kept: each emitted provider id, kind and body, in order.
type Emitted = Vec<(&'static str, &'static str, Vec<u8>)>;

/// The emit sink of the rows: keeps each emitted provider id, kind and body.
#[derive(Default)]
struct Kept {
    emitted: RefCell<Emitted>,
}

impl Emits for Kept {
    fn emitted(
        &self,
        provider: &'static str,
        kind: &'static str,
        body: &[u8],
    ) -> Result<(), Refusal> {
        self.emitted
            .borrow_mut()
            .push((provider, kind, body.to_vec()));
        Ok(())
    }
}

/// The grant table of the rows: `caller-p` calls `note`, `note-p` serves `note` and calls
/// `tick`, `tick-p` serves `tick`. Output: the table.
fn grants() -> Grants {
    Grants::new_serving(
        &[
            ("caller-p", Tier::T1, &["note.call"]),
            ("note-p", Tier::T1, &["note.call"]),
            ("tick-p", Tier::T1, &["note.call"]),
        ],
        &[("note", "note-p"), ("tick", "tick-p")],
        &TABLE,
    )
    .expect("the table builds")
}

/// A check that always passes. Input: the value. Output: nothing.
fn pass<T>(_: &T) -> Result<(), Refusal> {
    Ok(())
}

/// The `Failed` refusal of a gateway code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}

/// Serves one capability from `caller-p` with an emit sink and runs `inside` on the
/// provider's caller. Inputs: the capability and the provider's code. Output: the served
/// result, the emitted entries and how many refusals reached the refusal sink.
fn serving(
    capability: &'static Capability,
    inside: impl FnOnce(Caller<'_>) -> Result<(), Refusal>,
) -> (Result<(), Refusal>, Emitted, usize) {
    let grants = grants();
    let seen = Seen::default();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &seen, &AllOn).with_emits(&kept);
    let result =
        gateway
            .bind("caller-p")
            .serve(capability, (), pass, |provider, ()| inside(provider), pass);
    (result, kept.emitted.take(), seen.refused.get())
}

#[test]
fn emit_outside_a_served_call_is_refused() {
    let grants = grants();
    let seen = Seen::default();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &seen, &AllOn).with_emits(&kept);
    for plugin in ["caller-p", "note-p"] {
        assert_eq!(
            gateway.bind(plugin).emit("NoteWritten", b"{}"),
            Err(failed("capability_emit_outside_serve"))
        );
    }
    assert!(kept.emitted.borrow().is_empty());
    assert_eq!(seen.refused.get(), 0);
}

#[test]
fn emit_by_the_outer_plugin_during_its_served_call_is_refused() {
    let grants = grants();
    let seen = Seen::default();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &seen, &AllOn).with_emits(&kept);
    let caller = gateway.bind("caller-p");
    let result = caller.serve(
        &WRITE,
        (),
        pass,
        |_, ()| caller.emit("NoteWritten", b"{}"),
        pass,
    );
    assert_eq!(result, Err(failed("capability_emit_outside_serve")));
    assert!(kept.emitted.borrow().is_empty());
}

#[test]
fn emit_of_an_undeclared_kind_is_refused() {
    let (result, emitted, refused) = serving(&WRITE, |provider| provider.emit("NoteMoved", b"{}"));
    assert_eq!(result, Err(failed("capability_emit_undeclared")));
    assert!(emitted.is_empty());
    assert_eq!(refused, 0);
}

#[test]
fn emit_of_a_sibling_capability_kind_is_refused() {
    let (result, emitted, _) = serving(&WRITE, |provider| provider.emit("NoteCleared", b"{}"));
    assert_eq!(result, Err(failed("capability_emit_undeclared")));
    assert!(emitted.is_empty());
    let (result, emitted, _) = serving(&CLEAR, |provider| provider.emit("NoteWritten", b"{}"));
    assert_eq!(result, Err(failed("capability_emit_undeclared")));
    assert!(emitted.is_empty());
}

#[test]
fn emit_from_a_capability_without_emits_is_refused() {
    let (result, emitted, _) = serving(&PEEK, |provider| provider.emit("NoteWritten", b"{}"));
    assert_eq!(result, Err(failed("capability_emit_undeclared")));
    assert!(emitted.is_empty());
}

#[test]
fn emit_of_each_engine_kind_is_refused() {
    assert_eq!(ENGINE_PLUGIN_KINDS.len(), 11);
    for kind in ENGINE_PLUGIN_KINDS {
        let (result, emitted, _) = serving(&FORGED, |provider| provider.emit(kind, b"{}"));
        assert_eq!(result, Err(failed("capability_emit_engine_kind")), "{kind}");
        assert!(emitted.is_empty(), "{kind}");
    }
}

#[test]
fn emit_body_at_the_cap_passes_and_one_over_is_refused() {
    assert_eq!(EMIT_BODY_BYTES_MAX, 8_192);
    let at_cap = vec![b' '; EMIT_BODY_BYTES_MAX];
    let (result, emitted, _) = serving(&WRITE, |provider| provider.emit("NoteWritten", &at_cap));
    assert_eq!(result, Ok(()));
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].2.len(), EMIT_BODY_BYTES_MAX);
    let over = vec![b' '; EMIT_BODY_BYTES_MAX + 1];
    let (result, emitted, _) = serving(&WRITE, |provider| provider.emit("NoteWritten", &over));
    assert_eq!(result, Err(failed("capability_emit_too_large")));
    assert!(emitted.is_empty());
}

#[test]
fn emit_by_the_provider_reaches_the_sink_with_its_bound_id() {
    let (result, emitted, refused) = serving(&WRITE, |provider| {
        provider.emit("NoteWritten", br#"{"text":"hi"}"#)
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        emitted,
        [("note-p", "NoteWritten", br#"{"text":"hi"}"#.to_vec())]
    );
    assert_eq!(refused, 0);
}

#[test]
fn emit_on_a_gateway_without_emits_is_refused() {
    let grants = grants();
    let seen = Seen::default();
    let gateway = Gateway::new(&grants, &seen, &AllOn);
    let result = gateway.bind("caller-p").serve(
        &WRITE,
        (),
        pass,
        |provider, ()| provider.emit("NoteWritten", b"{}"),
        pass,
    );
    assert_eq!(result, Err(failed("capability_emit_unsupported")));
    assert_eq!(seen.refused.get(), 0);
}

#[test]
fn emit_at_hop_two_names_the_hop_two_provider() {
    let (result, emitted, _) = serving(&WRITE, |provider| {
        provider.serve(
            &TICK,
            (),
            pass,
            |inner, ()| inner.emit("TickCounted", b"{}"),
            pass,
        )?;
        provider.emit("NoteWritten", b"{}")
    });
    assert_eq!(result, Ok(()));
    assert_eq!(
        emitted,
        [
            ("tick-p", "TickCounted", b"{}".to_vec()),
            ("note-p", "NoteWritten", b"{}".to_vec()),
        ]
    );
}

#[test]
fn emit_by_a_caller_kept_after_its_served_call_is_refused() {
    let grants = grants();
    let seen = Seen::default();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &seen, &AllOn).with_emits(&kept);
    let caller = gateway.bind("caller-p");
    let held: Cell<Option<Caller<'_>>> = Cell::new(None);
    let result = caller.serve(
        &WRITE,
        (),
        pass,
        |provider, ()| {
            held.set(Some(provider));
            Ok(())
        },
        pass,
    );
    assert_eq!(result, Ok(()));
    let provider = held.get().expect("the provider's caller was kept");
    assert_eq!(
        provider.emit("NoteWritten", b"{}"),
        Err(failed("capability_emit_outside_serve"))
    );
    let again = caller.serve(
        &PEEK,
        (),
        pass,
        |_, ()| provider.emit("NoteWritten", b"{}"),
        pass,
    );
    assert_eq!(again, Err(failed("capability_emit_outside_serve")));
    assert!(kept.emitted.borrow().is_empty());
}
