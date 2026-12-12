use std::cell::RefCell;

use bus_gateway::{AllOn, Emits, Gateway, Grants, Refusals};
use kernel_plugin_host::permission::{self, Permission};
use sdk::fixture_served::host::Host;
use sdk::fixture_served::{clock, note};
use sdk::{Capability, Refusal, Tier};

use crate::fixture_served::{Bound, Providers, Served};

/// The plugin every row calls `note.write` from.
const CALLER: &str = "app-plugin";

/// The plugin that serves the `note` stem.
const NOTE: &str = "note-plugin";

/// The permission table the rows need: kernel `clock.now` and the served `note` stem.
const TABLE: [Permission; 4] = [
    Permission {
        name: "clock.now",
        tier: permission::Tier::Kernel,
        needs: "clock.read",
        emits: &[],
    },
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
];

/// A refusal sink that drops every refusal.
struct Dropped;

impl Refusals for Dropped {
    fn refused(&self, _: &'static str, _: &Capability, _: &Refusal) {}
}

/// The emit sink of the rows: keeps each emitted provider id, kind and body.
#[derive(Default)]
struct Kept {
    emitted: RefCell<Vec<(&'static str, &'static str, Vec<u8>)>>,
}

impl Emits for Kept {
    fn emitted(
        &self,
        provider: &'static str,
        events: &[(&'static str, &[u8])],
    ) -> Result<(), Refusal> {
        let mut kept = self.emitted.borrow_mut();
        for (kind, body) in events {
            kept.push((provider, kind, body.to_vec()));
        }
        Ok(())
    }
}

/// The kernel clock, which no row reaches.
struct NoClock;

impl clock::Provide for NoClock {
    fn now(&self, _: &'static str) -> Result<u64, Refusal> {
        Ok(0)
    }
}

/// The note plugin's served code: `write` emits `NoteWritten` with its text.
struct NotePlugin;

impl note::Serve for NotePlugin {
    fn write(&self, host: &dyn Host, _caller: &'static str, text: String) -> Result<(), Refusal> {
        note::emit_note_written(host, &note::NoteWritten { text })
    }

    fn clear(&self, _: &dyn Host, _: &'static str) -> Result<(), Refusal> {
        Ok(())
    }

    fn peek(&self, _: &dyn Host, _: &'static str) -> Result<u32, Refusal> {
        Ok(0)
    }
}

/// The grant table of the rows: `app-plugin` calls `note`, `note-plugin` serves it.
/// Output: the table.
fn grants() -> Grants {
    Grants::new_serving(
        &[(CALLER, Tier::T1, &["note.call"]), (NOTE, Tier::T1, &[])],
        &[("note", NOTE)],
        &TABLE,
    )
    .expect("the table builds")
}

#[test]
fn typed_emit_inside_a_served_call_is_recorded() {
    let grants = grants();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &Dropped, &AllOn).with_emits(&kept);
    let providers = Providers { clock: &NoClock };
    let served = Served {
        note: &NotePlugin,
        ..Served::NONE
    };
    let host = Bound::serving(gateway.bind(CALLER), &providers, &served);
    assert_eq!(note::write(&host, "hi".to_owned()), Ok(()));
    assert_eq!(
        kept.emitted.take(),
        [(NOTE, "NoteWritten", br#"{"text":"hi"}"#.to_vec())]
    );
}

#[test]
fn typed_emit_from_the_calling_plugin_is_refused() {
    let grants = grants();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &Dropped, &AllOn).with_emits(&kept);
    let providers = Providers { clock: &NoClock };
    let served = Served {
        note: &NotePlugin,
        ..Served::NONE
    };
    let host = Bound::serving(gateway.bind(CALLER), &providers, &served);
    let body = note::NoteWritten {
        text: "hi".to_owned(),
    };
    assert_eq!(
        note::emit_note_written(&host, &body),
        Err(Refusal::Failed {
            code: "capability_emit_outside_serve".into(),
        })
    );
    assert!(kept.emitted.borrow().is_empty());
}

/// A subscriber that keeps one line per call: the method, the seq and what it got.
#[derive(Default)]
struct Got {
    calls: RefCell<Vec<String>>,
}

impl note::Subscriber for Got {
    fn on_note_written(
        &self,
        _: &dyn Host,
        seq: u64,
        event: &note::NoteWritten,
    ) -> Result<(), Refusal> {
        self.calls
            .borrow_mut()
            .push(format!("written {seq} {}", event.text));
        Ok(())
    }

    fn on_note_cleared(
        &self,
        _: &dyn Host,
        seq: u64,
        event: &note::NoteCleared,
    ) -> Result<(), Refusal> {
        self.calls
            .borrow_mut()
            .push(format!("cleared {seq} {}", event.at));
        Ok(())
    }

    fn on_pruned(&self, _: &dyn Host, seq: u64, kind: &str) -> Result<(), Refusal> {
        self.calls.borrow_mut().push(format!("pruned {seq} {kind}"));
        Ok(())
    }
}

/// A failed refusal with a code. Input: the code. Output: the refusal.
fn failed(code: &str) -> Refusal {
    Refusal::Failed { code: code.into() }
}

#[test]
fn the_generated_subscriber_decodes_the_body_with_the_event_decoder() {
    let grants = grants();
    let kept = Kept::default();
    let gateway = Gateway::new(&grants, &Dropped, &AllOn).with_emits(&kept);
    let providers = Providers { clock: &NoClock };
    let served = Served {
        note: &NotePlugin,
        ..Served::NONE
    };
    let host = Bound::serving(gateway.bind(CALLER), &providers, &served);
    assert_eq!(note::write(&host, "hi".to_owned()), Ok(()));
    let (_, kind, written) = kept.emitted.take().remove(0);
    let cleared = sdk::event_body(&note::NoteCleared { at: u64::MAX });
    let got = Got::default();
    assert_eq!(note::deliver(&got, &host, 3, kind, Some(&written)), Ok(()));
    assert_eq!(
        note::deliver(&got, &host, 4, "NoteCleared", Some(&cleared)),
        Ok(())
    );
    assert_eq!(
        got.calls.take(),
        ["written 3 hi".to_owned(), format!("cleared 4 {}", u64::MAX)]
    );
    for (kind, body) in [
        ("NoteWritten", &b"{}"[..]),
        ("NoteWritten", &b"{\"text\":\"hi\",\"extra\":1}"[..]),
        ("NoteWritten", &b"not json"[..]),
        ("NoteCleared", &written[..]),
    ] {
        assert_eq!(
            note::deliver(&got, &host, 5, kind, Some(body)),
            Err(failed("subscriber_body_undecodable")),
            "{kind} {}",
            String::from_utf8_lossy(body)
        );
    }
    for kind in ["NoteRead", "", "plugin.note-plugin.NoteWritten"] {
        assert_eq!(
            note::deliver(&got, &host, 6, kind, Some(&written)),
            Err(failed("subscriber_kind_unknown")),
            "{kind}"
        );
    }
    assert!(got.calls.borrow().is_empty());
}

#[test]
fn a_pruned_record_reaches_on_pruned_without_a_body() {
    let grants = grants();
    let gateway = Gateway::new(&grants, &Dropped, &AllOn);
    let providers = Providers { clock: &NoClock };
    let host = Bound::serving(gateway.bind(CALLER), &providers, &Served::NONE);
    let got = Got::default();
    assert_eq!(note::deliver(&got, &host, 7, "NoteWritten", None), Ok(()));
    assert_eq!(note::deliver(&got, &host, 8, "NoteCleared", None), Ok(()));
    assert_eq!(
        got.calls.take(),
        ["pruned 7 NoteWritten", "pruned 8 NoteCleared"]
    );
    assert_eq!(
        note::deliver(&got, &host, 9, "NoteRead", None),
        Err(failed("subscriber_kind_unknown"))
    );
    assert!(got.calls.borrow().is_empty());
}
