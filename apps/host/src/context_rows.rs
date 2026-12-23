use crazyagent_plugin_context::{Records, read_settings, read_texts, write_settings};
use sdk::Refusal;
use sdk::generated::context_rows::{self, Order, StoredOrder, Texts};
use sdk::generated::storage;

/// The one plugin the provider answers, and the namespace it reads.
const CONTEXT: &str = "context";

/// The refusal a call from any other plugin gets.
pub const CALLER_REFUSED: &str = "context_rows_caller";

/// The `context_rows` provider of one request: the owner's texts and settings, read from
/// and saved to the context plugin's own namespace through the request's storage provider.
pub struct ContextRows<'s>(pub &'s dyn storage::Provide);

impl Records for ContextRows<'_> {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, Refusal> {
        self.0.get(CONTEXT, key)
    }

    fn put(&self, key: String, value: Vec<u8>) -> Result<(), Refusal> {
        self.0.put(CONTEXT, key, value)
    }

    fn remove(&self, key: String) -> Result<bool, Refusal> {
        self.0.remove(CONTEXT, key)
    }
}

/// Refuses every caller but the context plugin. Input: the caller the bus set. Output:
/// nothing or `CALLER_REFUSED`.
fn admitted(caller: &str) -> Result<(), Refusal> {
    match caller == CONTEXT {
        true => Ok(()),
        false => Err(Refusal::Rejected {
            code: CALLER_REFUSED.to_owned(),
        }),
    }
}

impl context_rows::Provide for ContextRows<'_> {
    fn texts(
        &self,
        caller: &'static str,
        project: String,
        agent: Option<u64>,
    ) -> Result<Texts, Refusal> {
        admitted(caller)?;
        read_texts(self, &project, agent)
    }

    fn settings(&self, caller: &'static str, project: String) -> Result<StoredOrder, Refusal> {
        admitted(caller)?;
        read_settings(self, &project)
    }

    fn save_settings(
        &self,
        caller: &'static str,
        project: String,
        order: Order,
        version: Option<u64>,
    ) -> Result<(), Refusal> {
        admitted(caller)?;
        write_settings(self, &project, &order, version)
    }
}
