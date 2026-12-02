use super::super::group::{GROUP_LINGERS, LEADER_LINGERS};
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

/// A running launch of `project` whose group is a `sleep` in a process group of its own,
/// with its IDE folder under `data`. Inputs: the project and the data folder. Output: the
/// launch.
fn lingering(project: &ProjectId, data: &Path) -> Running {
    let folder = data.join("ide").join(project.as_str());
    fs::create_dir_all(&folder).unwrap();
    let mut command = Command::new("/bin/sleep");
    command.arg("600").process_group(0);
    let child = kernel_processes::spawn_gate::spawn(&mut command).unwrap();
    let group = Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    Running {
        launch: 1,
        project: project.clone(),
        grants: Arc::default(),
        child,
        group,
        info: ServerInfo {
            url: String::new(),
            port: 0,
            server_port: 0,
            token_path: folder.join("token"),
            capability_path: folder.join("capability"),
            workspace: folder.clone(),
        },
        folder,
        policy: IdePolicy {
            access: AgentAccess::Sandboxed,
            network: AgentNetwork::Open,
            hooks: false,
            agent_files: Default::default(),
        },
        touched: Instant::now(),
        started: Instant::now(),
        ready: true,
        proxy: tokio::spawn(async {}),
        followed: None,
        refused: Arc::default(),
    }
}

#[tokio::test]
async fn a_server_group_that_outlives_its_kill_wait_refuses_the_hold_until_it_is_gone() {
    let data = scratch();
    let servers = servers_in(data.path(), IDLE_LIMIT);
    let id = project("lingers");
    let slot = servers.slot(&id).unwrap();
    *locked(&slot.state) = Some(lingering(&id, data.path()));
    GROUP_LINGERS.with(|cell| cell.set(true));
    let held = servers
        .hold_for_delete(&id)
        .await
        .err()
        .map(|error| error.0);
    GROUP_LINGERS.with(|cell| cell.set(false));
    assert_eq!(
        held.as_deref(),
        Some("ide_server_not_ended"),
        "a group still present after the kill wait refuses the hold"
    );
    assert!(
        servers.hold_for_delete(&id).await.is_ok(),
        "the group is gone, so the next hold is granted"
    );
}

/// A leader that outlives the kill wait and exits later is reaped by the next stop, whose
/// hold is then granted.
#[tokio::test]
async fn a_lingering_leader_that_exits_later_is_reaped_and_the_next_hold_is_granted() {
    let data = scratch();
    let servers = servers_in(data.path(), IDLE_LIMIT);
    let id = project("leader-lingers");
    let slot = servers.slot(&id).unwrap();
    let launch = lingering(&id, data.path());
    let leader = launch.group;
    *locked(&slot.state) = Some(launch);
    LEADER_LINGERS.with(|cell| cell.set(true));
    let held = servers
        .hold_for_delete(&id)
        .await
        .err()
        .map(|error| error.0);
    LEADER_LINGERS.with(|cell| cell.set(false));
    assert_eq!(held.as_deref(), Some("ide_server_not_ended"));
    let next = servers.hold_for_delete(&id).await;
    eprintln!(
        "next hold: {:?}",
        next.as_ref().err().map(|error| error.0.as_str())
    );
    assert_eq!(
        rustix::process::waitpid(Some(leader), rustix::process::WaitOptions::NOHANG).err(),
        Some(rustix::io::Errno::CHILD),
        "the engine reaped the leader it kept"
    );
    assert!(next.is_ok(), "the leader is reaped and its group gone");
}
