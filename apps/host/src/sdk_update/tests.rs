use super::UpdateCaps;
use kernel_processes::update::{Channel, read_channel};
use sdk::generated::update::{Provide, UpdateChannel};

#[test]
fn a_picked_channel_is_the_one_read_back() {
    let root = tempfile::tempdir().unwrap();
    let caps = UpdateCaps::new(root.path());
    caps.set_channel("screen", UpdateChannel::Dev).unwrap();
    assert_eq!(read_channel(root.path()).unwrap(), Channel::Dev);
    caps.set_channel("screen", UpdateChannel::Stable).unwrap();
    assert_eq!(read_channel(root.path()).unwrap(), Channel::Stable);
}

#[test]
fn a_missing_state_root_fails_with_the_kernels_code() {
    let root = tempfile::tempdir().unwrap();
    let gone = root.path().join("gone");
    let refused = UpdateCaps::new(&gone).set_channel("screen", UpdateChannel::Dev);
    assert_eq!(
        refused,
        Err(sdk::Refusal::Failed {
            code: "update_io".to_owned()
        })
    );
}
