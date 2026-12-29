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
    let providers = settings_only(&provider);
    let result = call_wire(
        &Bound::new(gateway.bind(plugin), &providers),
        capability,
        input,
    );
    (result, provider, refusals)
}

/// The providers of these rows: the given settings provider, every other one unused.
/// Input: the settings provider. Output: the providers.
fn settings_only(settings: &CountingProvider) -> Providers<'_> {
    Providers {
        context_rows: &UNUSED_CONTEXT_ROWS,
        editor: &UNUSED_EDITOR,
        exec: &crate::generated::Unprovided,
        questions: &crate::generated::Unprovided,
        agents: &crate::generated::Unprovided,
        git_publish: &crate::generated::Unprovided,
        git_remote: &crate::generated::Unprovided,
        landing: &crate::generated::Unprovided,
        events: &UNUSED_EVENTS,
        folders: &crate::generated::Unprovided,
        fs: &UNUSED_FS,
        message_rows: &crate::tests::NoMessageRows,
        model_rows: &UNUSED_MODEL_ROWS,
        model_store: &crate::generated::Unprovided,
        net: &UNUSED_NET,
        process: &UNUSED_PROCESS,
        project_policy: &crate::generated::Unprovided,
        programs: &crate::generated::Unprovided,
        project_rows: &UNUSED_PROJECT_ROWS,
        sandbox: &UNUSED_SANDBOX,
        secrets: &UNUSED_SECRETS,
        settings,
        service: &UNUSED_SERVICE,
        storage: &UNUSED_STORAGE,
        update: &UNUSED_UPDATE,
        workflow_graphs: &UNUSED_STORAGE,
    }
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
fn a_plugin_caller_or_host_named_in_the_wire_input_is_refused_before_any_call() {
    for field in ["plugin", "caller", "host"] {
        let body = std::str::from_utf8(SAVE_QUIT).expect("the input is UTF-8");
        let named = format!(r#"{{"{field}":"agent-quit",{}"#, &body[1..]);
        let (result, provider, refusals) = wired("reader", "settings.save_quit", named.as_bytes());
        assert_eq!(
            result,
            Err(coded(true, "capability_input_invalid")),
            "{field}"
        );
        assert_eq!(provider.calls.get(), 0, "{field}");
        assert!(refusals.seen.borrow().is_empty(), "{field}");
    }
}

#[test]
fn a_kernel_capability_named_on_the_wire_gets_the_typed_call_refusal() {
    let (result, provider, refusals) = wired("reader", "service.uninstall", b"{}");
    let typed = {
        let (grants, refusals) = (grants(), RecordingRefusals::default());
        let gateway = Gateway::new(&grants, &refusals, &AllOn);
        let settings = CountingProvider::answering(Ok(()));
        let providers = settings_only(&settings);
        sdk::Host::service_uninstall(&Bound::new(gateway.bind("reader"), &providers))
    };
    assert!(typed.is_err(), "a plugin without service.write is refused");
    assert_eq!(result.map(|_| ()), typed);
    assert_eq!(provider.calls.get(), 0);
    assert_eq!(refusals.seen.borrow().len(), 1);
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
fn a_wire_output_that_cannot_be_written_as_json_is_invalid_not_too_large() {
    let keyed: std::collections::BTreeMap<Vec<u8>, u8> = [(vec![1_u8], 1_u8)].into();
    assert_eq!(
        call_output(Ok(keyed)),
        Err(coded(false, "capability_output_invalid"))
    );
}

/// Every capability name the `.cap` files declare. Output: the names, at least one.
fn declared() -> Vec<String> {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../caps");
    let mut names = Vec::new();
    for entry in std::fs::read_dir(&folder).expect("the caps folder reads") {
        let path = entry.expect("a caps entry reads").path();
        if path.extension().is_none_or(|extension| extension != "cap") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("a cap file reads");
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("capability ") {
                let name = rest.split('(').next().expect("a capability line names it");
                names.push(name.trim().to_owned());
            }
        }
    }
    assert!(!names.is_empty());
    names
}

#[test]
fn every_capability_the_wire_runs_has_its_facts_and_an_unknown_name_has_neither() {
    let names = declared();
    for name in &names {
        let facts = sdk::generated::envelope::capability(name);
        assert_eq!(facts.map(|facts| facts.name), Some(name.as_str()), "{name}");
        let (result, _, _) = wired("reader", name, b"{}");
        assert_ne!(result, Err(coded(true, "capability_unknown")), "{name}");
    }
    for name in ["settings.nope", "", "settings", "SETTINGS.SAVE_QUIT"] {
        assert_eq!(sdk::generated::envelope::capability(name), None, "{name:?}");
        let (result, _, _) = wired("reader", name, b"{}");
        assert_eq!(result, Err(coded(true, "capability_unknown")), "{name:?}");
    }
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
