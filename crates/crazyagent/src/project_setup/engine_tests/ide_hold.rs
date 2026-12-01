use super::*;
#[cfg(target_os = "macos")]
use crate::engine::owner::{OwnerMutation, OwnerOperation, OwnerRequest};
#[cfg(target_os = "macos")]
use kernel_processes::terminal::{AgentId, Host};
#[cfg(target_os = "macos")]
use std::sync::Arc;

/// The Save both the desktop and the TUI send ends the project's open IDE once the new
/// level is committed, so nothing keeps running at the level the owner just changed.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn an_applied_access_save_stops_the_projects_running_ide() {
    use kernel_sandbox::policy::{AgentAccess, AgentPolicy};
    let engine = Engine::start().await;
    let mut owner = engine.owner().await;
    let project = ProjectId::new("setup-pooled").unwrap();
    let response = owner
        .setup_project(
            project.clone(),
            spec("Meal planner"),
            pooled_setup(vec![]),
            1,
        )
        .await
        .unwrap();
    assert_eq!(result(response), OwnerResult::Applied);
    let checkout = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let servers = engine
        .service
        .as_ref()
        .unwrap()
        .owner_runtime()
        .unwrap()
        .ide_servers();
    servers
        .open(
            &project,
            &std::fs::canonicalize(checkout.path()).unwrap(),
            &crate::ide::server::tests::cached_build(),
        )
        .await
        .unwrap();
    assert!(servers.group(&project).is_some());
    let view = owner.project_agent_policy(project.clone()).await.unwrap();
    let full = AgentPolicy {
        access: AgentAccess::Full,
        ..AgentPolicy::default()
    };
    let saved = owner
        .set_project_agent_policy(project.clone(), view.version, full, 2)
        .await
        .unwrap();
    assert_eq!(result(saved), OwnerResult::Applied);
    let deadline = std::time::Instant::now() + ENGINE_WAIT;
    while servers.group(&project).is_some() {
        assert!(
            std::time::Instant::now() < deadline,
            "the IDE kept running after its level was saved"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    engine.stop().await;
}

/// The name of the one project these rows set up.
#[cfg(target_os = "macos")]
const NAME: &str = "Ide hold";

/// Sets up a project of a test engine with one IDE terminal pane recorded for it whose warden
/// cannot arm, so ending it is held unconfirmed. Inputs: the engine, its owner client and the
/// pane's name. Output: the project, its folder, the terminal host, and the folder holding the
/// pane's profile.
#[cfg(target_os = "macos")]
async fn held_project(
    engine: &Engine,
    owner: &mut OwnerController,
    pane: &AgentId,
) -> (ProjectId, PathBuf, Arc<dyn Host>, tempfile::TempDir) {
    let project = ProjectId::new("ide-hold").unwrap();
    let response = owner
        .setup_project(project.clone(), spec(NAME), pooled_setup(vec![]), 1)
        .await
        .unwrap();
    assert_eq!(result(response), OwnerResult::Applied);
    let folder = owner
        .project_setup(project.clone())
        .await
        .unwrap()
        .unwrap()
        .project_folder();
    let runtime = engine.service.as_ref().unwrap().owner_runtime().unwrap();
    let host = runtime.terminal().unwrap();
    let place = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    runtime
        .ide_grants()
        .claim_unarmed_terminal_for_tests(&project, host.as_ref(), pane, place.path())
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    (project, folder, host, place)
}

/// Sends one owner mutation at the engine's current revision. Inputs: the engine, its owner
/// client, a request id and the mutation. Output: the result.
#[cfg(target_os = "macos")]
async fn apply(
    engine: &Engine,
    owner: &OwnerController,
    id: &str,
    mutation: OwnerMutation,
) -> OwnerResult {
    let revision = engine.rows("SELECT revision FROM state WHERE id=1");
    let request = OwnerRequest {
        protocol_version: crate::protocol::PROTOCOL_VERSION,
        request_id: crate::protocol::RequestId::new(id.to_owned()).unwrap(),
        expected_revision: crate::protocol::Cursor::new(u64::try_from(revision).unwrap()),
        operation: OwnerOperation::Apply { mutation },
    };
    let client = owner.shared_client().unwrap();
    result(client.request(request).await.unwrap().response)
}

/// A Delete of a project whose IDE terminal could not be confirmed stopped is refused with
/// `project_delete_ide_unconfirmed`, and the project's folder stays.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_project_delete_with_an_unconfirmed_ide_terminal_is_refused_with_the_owner_text() {
    let engine = Engine::start().await;
    let mut owner = engine.owner().await;
    let pane = AgentId::new("ide-00000000000000d1").unwrap();
    let (project, folder, host, _place) = held_project(&engine, &mut owner, &pane).await;
    let response = owner
        .delete_project(project.clone(), NAME.into(), 2)
        .await
        .unwrap();
    let deleted = result(response);
    let _ = host.kill(&pane);
    let kept = folder.is_dir();
    drop(owner);
    engine.stop().await;
    assert_eq!(deleted, rejected("project_delete_ide_unconfirmed"));
    assert!(kept, "a refused Delete removed the project's folder");
}

/// A Move of a project whose IDE terminal could not be confirmed stopped is refused with
/// `project_move_ide_unconfirmed`, and the project stays where it was.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn a_project_move_with_an_unconfirmed_ide_terminal_is_refused_with_the_owner_text() {
    let engine = Engine::start().await;
    let mut owner = engine.owner().await;
    let pane = AgentId::new("ide-00000000000000e1").unwrap();
    let (project, folder, host, _place) = held_project(&engine, &mut owner, &pane).await;
    let second = tempfile::tempdir_in(std::fs::canonicalize("/tmp").unwrap()).unwrap();
    let home = OwnerMutation::SetProjectsHome {
        path: second.path().to_str().unwrap().into(),
    };
    let picked = apply(&engine, &owner, "ide-hold-home-1", home).await;
    let ask = OwnerMutation::MoveProjectHome {
        project_id: project.clone(),
        mode: crate::projects_home::AddMode::Move,
        overrides: Vec::new(),
    };
    let moved = apply(&engine, &owner, "ide-hold-move-1", ask).await;
    let _ = host.kill(&pane);
    let kept = folder.is_dir();
    drop(owner);
    engine.stop().await;
    assert_eq!(picked, OwnerResult::Applied);
    assert_eq!(moved, rejected("project_move_ide_unconfirmed"));
    assert!(kept, "a refused Move took the project out of its folder");
}
