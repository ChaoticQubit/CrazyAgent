use crazyagent::protocol::CredentialRef;
use crazyagent::storage::account_keys::farm_gate;
use std::ffi::OsStr;

#[test]
fn a_test_build_off_the_farm_stops_before_it_opens_a_secret_store() {
    let flag = std::env::var_os(farm_gate::FARM_STORE_FLAG);
    let runner = std::env::var_os("RUNNER_ENVIRONMENT");
    if farm_gate::allowed(flag.as_deref(), runner.as_deref()) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    assert_eq!(farm_gate::store_opens(), 0);
    let opened = std::panic::catch_unwind(|| farm_gate::open_keys(root.path()));
    assert!(
        opened.is_err(),
        "the gate let a test build open the secret store"
    );
    assert_eq!(farm_gate::store_opens(), 0);
}

#[test]
fn only_the_farm_flag_on_a_github_hosted_runner_opens_the_secret_store() {
    let hosted = Some(OsStr::new("github-hosted"));
    let on = Some(OsStr::new("1"));
    assert!(farm_gate::allowed(on, hosted));
    assert!(!farm_gate::allowed(None, hosted));
    assert!(!farm_gate::allowed(on, None));
    assert!(!farm_gate::allowed(on, Some(OsStr::new("self-hosted"))));
    assert!(!farm_gate::allowed(Some(OsStr::new("0")), hosted));
    assert!(!farm_gate::allowed(Some(OsStr::new("true")), hosted));
}

#[test]
fn a_stored_key_check_off_the_farm_stops_before_it_reads_a_secret_store() {
    let flag = std::env::var_os(farm_gate::FARM_STORE_FLAG);
    let runner = std::env::var_os("RUNNER_ENVIRONMENT");
    if farm_gate::allowed(flag.as_deref(), runner.as_deref()) {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let credential = CredentialRef::new("anthropic-key-gate-row-3").unwrap();
    let checked = std::panic::catch_unwind(|| {
        farm_gate::stored_equals(root.path(), &credential, b"sk-gate-row-3")
    });
    assert!(
        checked.is_err(),
        "the gate let a test build read the secret store"
    );
    assert_eq!(farm_gate::store_opens(), 0);
}
