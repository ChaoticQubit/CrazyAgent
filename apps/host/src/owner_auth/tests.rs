use super::KEYS;
use kernel_sandbox::profile::consts::ENGINE_SECRET_FILES;

/// The capability names in the kernel engine secret list are exactly the host's owner keys,
/// in order, so every profile built on that list, the engine's and the host's, denies each
/// owner capability file by name.
#[test]
fn the_engine_secret_cap_names_equal_the_host_keys() {
    let named: Vec<&str> = ENGINE_SECRET_FILES
        .iter()
        .copied()
        .filter(|name| name.ends_with(".cap"))
        .collect();
    assert_eq!(named, KEYS, "the engine secret cap names");
}
