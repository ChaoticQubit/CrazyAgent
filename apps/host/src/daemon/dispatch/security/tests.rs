use super::*;

#[test]
fn a_state_root_names_its_own_keychain_item() {
    assert_eq!(
        namespace(Path::new("/state/one")),
        "dev.crazyagent.ed3e94af67b95"
    );
    assert_eq!(namespace(Path::new("")), "dev.crazyagent.ee3b0c44298fc");
    assert_ne!(
        namespace(Path::new("/state/one/")),
        namespace(Path::new("/state/one"))
    );
}
