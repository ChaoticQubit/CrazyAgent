use super::{Servers, bridge, failure, finish, group_present, locked};
use crate::engine::EngineError;
use crate::protocol::ProjectId;
use std::sync::Arc;

/// Keeps a project's IDE refused while its Delete everything runs. Made by
/// [`Servers::hold_for_delete`]; dropping it ends the refusal, on every way out of the delete.
pub struct DeleteHold<'a> {
    servers: &'a Servers,
    project: ProjectId,
}

impl Drop for DeleteHold<'_> {
    fn drop(&mut self) {
        let mut deleting = locked(&self.servers.deleting);
        let holds = deleting
            .get_mut(&self.project)
            .expect("a live hold is counted");
        assert!(*holds > 0);
        *holds -= 1;
        if *holds == 0 {
            deleting.remove(&self.project);
        }
    }
}

impl Servers {
    /// Stops a project's server as [`Servers::stop`] does and tells whether its capability
    /// was revoked whole and every group of its launches is gone. Input: the project.
    /// Output: whether one was running, and Ok or the revoke's failure,
    /// `ide_terminal_not_ended` for a terminal pane left, `ide_server_not_ended` for a group
    /// still present after its kill wait.
    pub(super) async fn stopped(&self, project: &ProjectId) -> (bool, Result<(), EngineError>) {
        let Some(slot) = locked(&self.slots).get(project).cloned() else {
            return (false, Ok(()));
        };
        let _start = slot.start.lock().await;
        let running = locked(&slot.state).take();
        let (was_running, stopped) = match running {
            Some(running) => (true, finish(&slot, running).await),
            None => (false, Ok(())),
        };
        let lingering = {
            let mut lingers = locked(&slot.lingers);
            lingers.retain(|group| group_present(*group));
            !lingers.is_empty()
        };
        match stopped {
            Ok(()) if lingering => (was_running, Err(failure("ide_server_not_ended"))),
            stopped => (was_running, stopped),
        }
    }

    /// Stops a project's server for Delete everything or a project move and refuses its
    /// opens while the returned hold lives, so no server or IDE terminal runs inside folders
    /// on their way to the Trash or the projects home. The hold counts before the stop waits
    /// for the start lock, so an open already starting is stopped here and a later one is
    /// refused. The project's capability is revoked here even with no server running, so a
    /// terminal pane an earlier stop could not end is tried again and refuses the hold.
    /// Input: the project. Output: the hold, or the revoke's failure with the hold already
    /// let go, `ide_terminal_not_ended` for a terminal pane left.
    pub async fn hold_for_delete(
        &self,
        project: &ProjectId,
    ) -> Result<DeleteHold<'_>, EngineError> {
        *locked(&self.deleting).entry(project.clone()).or_default() += 1;
        let hold = DeleteHold {
            servers: self,
            project: project.clone(),
        };
        self.stopped(project).await.1?;
        revoke(&self.grants, project).await?;
        Ok(hold)
    }
}

/// Revokes a project's capability off the async runtime, since ending its terminal panes
/// waits for their process groups. Inputs: the grants and the project. Output: Ok, or the
/// revoke's failure, `ide_terminal_not_ended` also when the blocking step itself failed.
pub(super) async fn revoke(
    grants: &Arc<bridge::Grants>,
    project: &ProjectId,
) -> Result<(), EngineError> {
    let (grants, project) = (Arc::clone(grants), project.clone());
    tokio::task::spawn_blocking(move || grants.revoke(&project))
        .await
        .unwrap_or_else(|_| Err(failure("ide_terminal_not_ended")))
}
