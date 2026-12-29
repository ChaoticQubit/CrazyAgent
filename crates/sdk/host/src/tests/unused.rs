//! The providers rows pass and never reach, and the one that records secret calls.

use std::cell::RefCell;

use sdk::Refusal;
use sdk::generated::message_rows;
use sdk::secrets::{self, Secret};

use super::*;

/// The context rows provider of rows that never reach it.
pub(super) struct UnusedContextRows;

/// The one `UnusedContextRows` the rows pass.
pub(super) const UNUSED_CONTEXT_ROWS: UnusedContextRows = UnusedContextRows;

impl sdk::generated::context_rows::Provide for UnusedContextRows {
    fn texts(
        &self,
        caller: &'static str,
        _: alloc::string::String,
        _: Option<u64>,
    ) -> Result<sdk::generated::context_rows::Texts, Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }

    fn settings(
        &self,
        caller: &'static str,
        _: alloc::string::String,
    ) -> Result<sdk::generated::context_rows::StoredOrder, Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }

    fn save_settings(
        &self,
        caller: &'static str,
        _: alloc::string::String,
        _: sdk::generated::context_rows::Order,
        _: Option<u64>,
    ) -> Result<(), Refusal> {
        panic!("the context rows provider was reached by {caller}");
    }
}

/// The editor provider of rows that never reach it.
pub(super) struct UnusedEditor;

/// The one `UnusedEditor` the rows pass.
pub(super) const UNUSED_EDITOR: UnusedEditor = UnusedEditor;

impl sdk::generated::editor::Provide for UnusedEditor {
    fn spawn(
        &self,
        caller: &'static str,
        _: sdk::generated::editor::EditorLaunch,
    ) -> Result<u32, Refusal> {
        panic!("the editor provider was reached by {caller}");
    }

    fn extensions(
        &self,
        caller: &'static str,
        _: String,
    ) -> Result<sdk::generated::editor::Extensions, Refusal> {
        panic!("the editor provider was reached by {caller}");
    }

    fn approve_extension(
        &self,
        caller: &'static str,
        _: String,
        _: String,
        _: String,
    ) -> Result<sdk::generated::editor::Extension, Refusal> {
        panic!("the editor provider was reached by {caller}");
    }

    fn run_mode(
        &self,
        caller: &'static str,
        _: String,
    ) -> Result<sdk::generated::editor::RunMode, Refusal> {
        panic!("the editor provider was reached by {caller}");
    }

    fn save_run_mode(
        &self,
        caller: &'static str,
        _: String,
        _: sdk::generated::editor::RunMode,
    ) -> Result<(), Refusal> {
        panic!("the editor provider was reached by {caller}");
    }
}

/// The process provider of rows that never reach it.
pub(super) struct UnusedProcess;

/// The one `UnusedProcess` the rows pass.
pub(super) const UNUSED_PROCESS: UnusedProcess = UnusedProcess;

impl sdk::process::Provide for UnusedProcess {
    fn install(
        &self,
        caller: &'static str,
        _: sdk::process::InstallRecipe,
    ) -> Result<sdk::process::InstallResult, Refusal> {
        panic!("the process provider was reached by {caller}");
    }
}

/// The projects home watch provider of rows that never reach it.
pub(super) struct UnusedFs;

/// The one `UnusedFs` the rows pass.
pub(super) const UNUSED_FS: UnusedFs = UnusedFs;

impl sdk::generated::fs::Provide for UnusedFs {
    fn watch_home(
        &self,
        caller: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<sdk::generated::fs::HomeFolders, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_project(
        &self,
        caller: &'static str,
        _: String,
        _: String,
    ) -> Result<sdk::generated::fs::Moved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn end_home_move(&self, caller: &'static str, _: bool) -> Result<(), Refusal> {
        panic!("the fs provider was reached by {caller}");
    }

    fn move_home(
        &self,
        caller: &'static str,
        _: sdk::generated::fs::Pick,
    ) -> Result<sdk::generated::fs::HomeMoved, Refusal> {
        panic!("the fs provider was reached by {caller}");
    }
}

/// The model rows provider of rows that never reach it.
pub(super) struct UnusedModelRows;

/// The one `UnusedModelRows` the rows pass.
pub(super) const UNUSED_MODEL_ROWS: UnusedModelRows = UnusedModelRows;

impl sdk::generated::model_rows::Provide for UnusedModelRows {
    fn accounts(
        &self,
        caller: &'static str,
        _: Option<u64>,
        _: u16,
    ) -> Result<sdk::generated::model_rows::AccountRowPage, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }

    fn choice(
        &self,
        caller: &'static str,
        _: String,
        _: Option<String>,
    ) -> Result<sdk::generated::model_rows::ChoiceRows, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }

    fn usage(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
    ) -> Result<sdk::generated::model_rows::UsageSums, Refusal> {
        panic!("the model rows provider was reached by {caller}");
    }
}

/// The projects read provider of rows that never reach it.
pub(super) struct UnusedProjectRows;

/// The one `UnusedProjectRows` the rows pass.
pub(super) const UNUSED_PROJECT_ROWS: UnusedProjectRows = UnusedProjectRows;

impl sdk::generated::project_rows::Provide for UnusedProjectRows {
    fn page(
        &self,
        caller: &'static str,
        _: Option<String>,
        _: u16,
    ) -> Result<sdk::generated::project_rows::RowsPage, Refusal> {
        panic!("the projects read provider was reached by {caller}");
    }
}

/// The message store provider of every host row, none of which reaches it.
pub(crate) struct NoMessageRows;

impl message_rows::Provide for NoMessageRows {
    fn send(
        &self,
        caller: &'static str,
        _: message_rows::NewMessage,
        _: u64,
    ) -> Result<u64, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn reply(
        &self,
        caller: &'static str,
        _: message_rows::Party,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<u64, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn withdraw(&self, caller: &'static str, _: u64, _: u64) -> Result<bool, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn pending(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn unread(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn unseen(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn outbox(
        &self,
        caller: &'static str,
        _: u64,
        _: u16,
    ) -> Result<Vec<message_rows::Message>, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn mark(
        &self,
        caller: &'static str,
        _: u64,
        _: message_rows::Receipt,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn message(&self, caller: &'static str, _: u64) -> Result<message_rows::Message, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn requeue_dead(&self, caller: &'static str, _: u64, _: u64) -> Result<u32, Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn delivered_into(&self, caller: &'static str, _: Vec<u64>, _: String) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }

    fn requeue_aborted(
        &self,
        caller: &'static str,
        _: u64,
        _: u64,
        _: String,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the message store provider was reached by {caller}");
    }
}

/// The sandbox provider of rows that never reach it.
pub(super) struct UnusedSandbox;

/// The one `UnusedSandbox` the rows pass.
pub(super) const UNUSED_SANDBOX: UnusedSandbox = UnusedSandbox;

impl sdk::generated::sandbox::Provide for UnusedSandbox {
    fn save_settings(
        &self,
        caller: &'static str,
        _: sdk::generated::sandbox::SandboxSettings,
        _: u64,
    ) -> Result<(), Refusal> {
        panic!("the sandbox provider was reached by {caller}");
    }

    fn settings(
        &self,
        caller: &'static str,
    ) -> Result<sdk::generated::sandbox::StoredSandboxSettings, Refusal> {
        panic!("the sandbox provider was reached by {caller}");
    }
}

/// The secrets provider of rows that never reach it.
pub(super) struct UnusedSecrets;

/// The one `UnusedSecrets` the rows pass.
pub(super) const UNUSED_SECRETS: UnusedSecrets = UnusedSecrets;

impl secrets::Provide for UnusedSecrets {
    fn put_from_owner(&self, caller: &'static str, _: String) -> Result<Secret, Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }

    fn find(&self, caller: &'static str, _: String) -> Result<Option<Secret>, Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }

    fn forget(&self, caller: &'static str, _: Secret) -> Result<(), Refusal> {
        panic!("the secrets provider was reached by {caller}");
    }
}

/// The secrets provider fake: counts calls and keeps each caller, answering handle 7.
#[derive(Default)]
pub(super) struct CountingSecrets {
    pub(super) callers: RefCell<Vec<(&'static str, &'static str)>>,
}

impl secrets::Provide for CountingSecrets {
    fn put_from_owner(&self, caller: &'static str, _: String) -> Result<Secret, Refusal> {
        self.callers.borrow_mut().push(("put_from_owner", caller));
        Ok(Secret::from_kernel(7))
    }

    fn find(&self, caller: &'static str, _: String) -> Result<Option<Secret>, Refusal> {
        self.callers.borrow_mut().push(("find", caller));
        Ok(Some(Secret::from_kernel(7)))
    }

    fn forget(&self, caller: &'static str, _: Secret) -> Result<(), Refusal> {
        self.callers.borrow_mut().push(("forget", caller));
        Ok(())
    }
}
