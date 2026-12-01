use kernel_plugin_host::generated::permissions::{BUNDLED_GRANTS, PERMISSIONS};

/// The message reads and writes are kernel permissions some capability needs, and no
/// bundled plugin but comms holds either one, and at most one plugin does.
#[test]
fn message_rows_is_granted_only_to_comms() {
    for needed in ["message_rows.read", "message_rows.write"] {
        assert!(
            PERMISSIONS
                .iter()
                .any(|permission| permission.needs == needed),
            "{needed} is no capability's needs"
        );
        let holders: Vec<&str> = BUNDLED_GRANTS
            .iter()
            .filter(|grant| grant.permissions.contains(&needed))
            .map(|grant| grant.plugin)
            .collect();
        assert!(holders.len() <= 1, "{needed} held by {holders:?}");
        assert!(
            holders.iter().all(|plugin| *plugin == "comms"),
            "{needed} held by {holders:?}"
        );
    }
}
