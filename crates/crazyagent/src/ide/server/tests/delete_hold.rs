use super::*;

/// A project's IDE stays refused until the last Delete everything holding it ends, and the
/// open then goes on to its next check.
#[tokio::test]
async fn a_projects_ide_stays_refused_until_its_last_delete_hold_ends() {
    let folder = scratch();
    let servers = servers_in(folder.path(), Duration::from_secs(60));
    let held = project("held");
    let open = || servers.open(&held, folder.path(), folder.path());
    let first = servers.hold_for_delete(&held).await.unwrap();
    let second = servers.hold_for_delete(&held).await.unwrap();
    drop(first);
    assert_eq!(open().await.unwrap_err().0, "ide_project_deleting");
    drop(second);
    assert_eq!(open().await.unwrap_err().0, "ide_build_invalid");
}

/// A Delete everything counts its hold before its stop waits for the start lock, so an open
/// that arrives while the stop waits is refused.
#[tokio::test]
async fn a_delete_hold_counts_before_its_stop_waits_for_the_start_lock() {
    let data = scratch();
    let servers = servers_in(data.path(), IDLE_LIMIT);
    let id = project("held-open");
    let held = Arc::clone(&servers.slot(&id).unwrap().start)
        .lock_owned()
        .await;
    let mut holding = std::pin::pin!(servers.hold_for_delete(&id));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut holding)
            .await
            .is_err(),
        "the stop must wait for the start lock"
    );
    assert!(
        servers.deleting(&id),
        "an open arriving while the stop waits must be refused"
    );
    drop(held);
    drop(holding.await.unwrap());
    assert!(!servers.deleting(&id));
}

/// A hold that lands while an open is still starting waits for that open and stops what it
/// started, and the next open is refused.
#[tokio::test]
async fn a_delete_hold_landing_on_a_starting_open_stops_what_it_started() {
    let checkout = scratch();
    let data = scratch();
    let servers = servers_in(data.path(), IDLE_LIMIT);
    let starting = project("starting");
    let recorded = data.path().join("ide").join("starting").join(GROUP);
    let build = cached_build();
    let opening = servers.open(&starting, checkout.path(), &build);
    let holding = async {
        let deadline = Instant::now() + START_LIMIT;
        let group = loop {
            if let Some((group, _)) = recorded_group(&recorded) {
                break group.as_raw_nonzero().get();
            }
            assert!(
                Instant::now() < deadline,
                "the launch never recorded its group"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        (group, servers.hold_for_delete(&starting).await.unwrap())
    };
    let (opened, (group, hold)) = tokio::join!(opening, holding);
    assert!(opened.is_ok(), "{opened:?}");
    gone(group).await;
    assert_eq!(
        servers
            .open(&starting, checkout.path(), &build)
            .await
            .unwrap_err()
            .0,
        "ide_project_deleting"
    );
    drop(hold);
    servers.stop_all().await;
}
