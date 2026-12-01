use sdk::generated::envelope::call_wire;
use sdk::wire::{CALL_BYTES_MAX, call_output, refusal_to_wire};

use super::*;

/// The `settings.save_quit` input of the rows' settings, as a TS plugin sends it.
const SAVE_QUIT: &[u8] = br#"{"settings":{"on_quit":"stop","left_running":"never","hours":12}}"#;

/// Runs one wire call through a host bound to a plugin, over the counting settings
/// provider and the recording refusal sink. Inputs: the plugin, the capability name and
/// the input. Output: the result, the provider and the refusals seen.
fn wired(
    plugin: &'static str,
    capability: &str,
    input: &[u8],
) -> (
    Result<Vec<u8>, Refusal>,
    CountingProvider,
    RecordingRefusals,
) {
    let (grants, provider, refusals) = (
        grants(),
        CountingProvider::answering(Ok(())),
        RecordingRefusals::default(),
    );
    let gateway = Gateway::new(&grants, &refusals, &AllOn);
    let providers = Providers {
        editor: &UNUSED_EDITOR,
        events: &UNUSED_EVENTS,
        fs: &UNUSED_FS,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings: &provider,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
    };
    let result = call_wire(
        &Bound::new(gateway.bind(plugin), &providers),
        capability,
        input,
    );
    (result, provider, refusals)
}

/// A refusal with a code. Inputs: whether it is a rejection, and the code. Output: it.
fn coded(rejected: bool, code: &str) -> Refusal {
    let code = code.to_owned();
    if rejected {
        Refusal::Rejected { code }
    } else {
        Refusal::Failed { code }
    }
}

#[test]
fn a_wire_call_runs_as_the_bound_plugin_and_writes_the_output() {
    let (result, provider, refusals) = wired("agent-quit", "settings.save_quit", SAVE_QUIT);
    assert_eq!(result, Ok(b"null".to_vec()));
    assert_eq!(provider.calls.get(), 1);
    assert_eq!(provider.caller.get(), Some("agent-quit"));
    assert_eq!(provider.last.get(), Some(quit()));
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn a_wire_call_refusal_is_the_typed_call_refusal_unchanged() {
    let (result, provider, refusals) = wired("reader", "settings.save_quit", SAVE_QUIT);
    let typed = Refusal::NotGranted {
        capability: "settings.save_quit",
        needs: "settings.write",
    };
    assert_eq!(result, Err(typed.clone()));
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(
        refusals.seen.borrow().as_slice(),
        [("reader", "settings.save_quit", typed)]
    );
}

#[test]
fn a_plugin_named_in_the_wire_input_is_refused_before_any_call() {
    let named = br#"{"plugin":"agent-quit","settings":{"on_quit":"stop","left_running":"never","hours":12}}"#;
    let (result, provider, refusals) = wired("reader", "settings.save_quit", named);
    assert_eq!(result, Err(coded(true, "capability_input_invalid")));
    assert_eq!(provider.calls.get(), 0);
    assert!(refusals.seen.borrow().is_empty());
}

#[test]
fn a_wire_input_over_the_frame_bound_is_refused_before_it_is_read() {
    let mut padded = SAVE_QUIT.to_vec();
    padded.resize(CALL_BYTES_MAX, b' ');
    let (fits, provider, _) = wired("agent-quit", "settings.save_quit", &padded);
    assert_eq!(fits, Ok(b"null".to_vec()));
    assert_eq!(provider.calls.get(), 1);
    padded.push(b' ');
    let (over, provider, _) = wired("agent-quit", "settings.save_quit", &padded);
    assert_eq!(over, Err(coded(true, "capability_input_too_large")));
    assert_eq!(provider.calls.get(), 0);
    let garbage = vec![b'{'; CALL_BYTES_MAX + 1];
    let (unread, _, _) = wired("agent-quit", "settings.save_quit", &garbage);
    assert_eq!(unread, Err(coded(true, "capability_input_too_large")));
}

#[test]
fn a_wire_output_over_the_frame_bound_fails_and_a_refusal_passes_unchanged() {
    let big = vec!["a".repeat(1_024); CALL_BYTES_MAX / 1_024 + 1];
    assert_eq!(
        call_output(Ok(big)),
        Err(coded(false, "capability_output_too_large"))
    );
    let small = vec!["a".repeat(1_024); 4];
    assert!(call_output(Ok(small)).is_ok_and(|bytes| bytes.len() <= CALL_BYTES_MAX));
    let refused: Result<(), Refusal> = Err(coded(true, "settings_locked"));
    assert_eq!(call_output(refused), Err(coded(true, "settings_locked")));
}

#[test]
fn an_unknown_capability_on_the_wire_is_refused_not_a_panic() {
    for name in [
        "settings.nope",
        "",
        "settings.save_quit.x",
        "SETTINGS.SAVE_QUIT",
        "settings",
    ] {
        let (result, provider, refusals) = wired("agent-quit", name, SAVE_QUIT);
        assert_eq!(result, Err(coded(true, "capability_unknown")), "{name:?}");
        assert_eq!(provider.calls.get(), 0, "{name:?}");
        assert!(refusals.seen.borrow().is_empty(), "{name:?}");
    }
}

#[test]
fn a_refusal_goes_on_the_wire_as_the_ts_sdk_reads_it() {
    let cap = "settings.save_quit";
    let cases: [(Refusal, &[(&str, &str)]); 5] = [
        (
            Refusal::NotGranted {
                capability: cap,
                needs: "settings.write",
            },
            &[
                ("kind", "not_granted"),
                ("capability", cap),
                ("needs", "settings.write"),
            ],
        ),
        (
            Refusal::TierTooHigh { capability: cap },
            &[("kind", "tier_too_high"), ("capability", cap)],
        ),
        (
            Refusal::PluginOff { capability: cap },
            &[("kind", "plugin_off"), ("capability", cap)],
        ),
        (coded(true, "x_y"), &[("kind", "rejected"), ("code", "x_y")]),
        (coded(false, "x_y"), &[("kind", "failed"), ("code", "x_y")]),
    ];
    for (refusal, fields) in cases {
        let wire = refusal_to_wire(&refusal);
        assert_eq!(
            wire.as_object().map(|object| object.len()),
            Some(fields.len())
        );
        for (key, value) in fields {
            assert_eq!(wire[*key], *value, "{refusal:?} {key}");
        }
    }
}
