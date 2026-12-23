use alloc::string::String;
use alloc::vec::Vec;
use sdk::Refusal;
use sdk::generated::context::{self, Bundle, Item, Order, Serve, Source, SourceSpec};
use sdk::generated::context_rows;

/// The context plugin's server for the `context` stem: it holds no state; every read and
/// save goes through the host the gateway bound to the context plugin.
pub struct Context;

/// The served provider the engine's generated `served()` names for the `context` stem.
pub static CONTEXT: Context = Context;

impl Serve for Context {
    /// Serves one agent's instructions to a calling plugin, as `bundle` builds them. Inputs:
    /// the host bound to the context plugin, the calling plugin's id, the project id, the agent id and the budget of
    /// the given part. Output: the bundle, or the refusal.
    fn bundle(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        agent: u64,
        budget: u32,
    ) -> Result<Bundle, Refusal> {
        crate::bundle(host, project, agent, budget)
    }

    /// Saves a calling plugin's order for a project over the stored settings it reads
    /// first, naming the version it read, so a save that lands in between makes this one
    /// stale. The budget is checked before any host call. Inputs: the host bound to the
    /// context plugin, the calling plugin's id, the project id and the order. Output: nothing, `BUDGET_FIXED`, or
    /// the refusal.
    fn save_settings(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        order: Order,
    ) -> Result<(), Refusal> {
        if order.budget != crate::BUDGET {
            return Err(Refusal::Rejected {
                code: crate::BUDGET_FIXED.into(),
            });
        }
        let stored = crate::settings(host, project.clone())?;
        crate::save(host, project, rows_order(order), Some(stored.version))
    }

    /// Registers a calling plugin's source under the plugin the gateway bound, never one an
    /// input names. Inputs: the host bound to the context plugin, the caller and the spec.
    /// Output: nothing or the refusal.
    fn register_source(
        &self,
        host: &dyn sdk::Host,
        caller: &'static str,
        spec: SourceSpec,
    ) -> Result<(), Refusal> {
        crate::register_source(host, caller, spec)
    }

    /// Searches one project's pushed items. Inputs: the host bound to the context plugin,
    /// the caller, the project, the query, the sources and the budget. Output: the items or
    /// the refusal.
    fn search(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        project: String,
        query: String,
        sources: Vec<Source>,
        budget: u32,
    ) -> Result<Vec<Item>, Refusal> {
        crate::search(host, project, query, sources, budget)
    }
}

/// The `context_rows` order of a served order, field by field. Input: the order. Output:
/// the same order as `context_rows` spells it.
fn rows_order(order: Order) -> context_rows::Order {
    context_rows::Order {
        mode: match order.mode {
            context::Mode::ProjectOnly => context_rows::Mode::ProjectOnly,
            context::Mode::AppOnly => context_rows::Mode::AppOnly,
            context::Mode::Both => context_rows::Mode::Both,
        },
        repeated: match order.repeated {
            context::Repeated::LeaveOut => context_rows::Repeated::LeaveOut,
            context::Repeated::Keep => context_rows::Repeated::Keep,
        },
        edits: match order.edits {
            context::Edits::NextMessage => context_rows::Edits::NextMessage,
            context::Edits::Restart => context_rows::Edits::Restart,
            context::Edits::Badge => context_rows::Edits::Badge,
        },
        budget: order.budget,
    }
}
