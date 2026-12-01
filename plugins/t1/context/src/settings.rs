use alloc::string::String;
use sdk::Refusal;
use sdk::generated::context_rows::{self, Order, StoredOrder};

/// The most bytes of instructions every agent of a project receives before its own text,
/// the one budget an order holds until the owner can change it.
pub const BUDGET: u32 = 64 * 1024;

/// The refusal a save gets for an order whose budget is not `BUDGET`.
pub const BUDGET_FIXED: &str = "context_budget_fixed";

/// The failure for a stored order whose budget is not `BUDGET`, which no save writes.
const SETTINGS_INVALID: &str = "context_settings_invalid";

const _: () = assert!(BUDGET as usize == crate::GIVEN_BYTES_MAX);

/// Reads the instruction settings of a project through `context_rows.settings`. Inputs:
/// the host the kernel bound to this plugin and the project id. Output: the stored order
/// with the version a save names, `context_settings_invalid` for an order past the fixed
/// budget, or the bus refusal.
pub fn settings(host: &dyn sdk::Host, project: String) -> Result<StoredOrder, Refusal> {
    let stored = context_rows::settings(host, project)?;
    if stored.order.budget != BUDGET {
        return Err(Refusal::Failed {
            code: SETTINGS_INVALID.into(),
        });
    }
    Ok(stored)
}

/// Saves the instruction settings of a project through `context_rows.save_settings` when
/// the order keeps the fixed budget, checked before any host call so it wins over every
/// other refusal. Inputs: the host, the project id, the order and the version the owner
/// read, none to replace settings that could not be read. Output: nothing, `BUDGET_FIXED`,
/// or the bus refusal.
pub fn save(
    host: &dyn sdk::Host,
    project: String,
    order: Order,
    version: Option<u64>,
) -> Result<(), Refusal> {
    if order.budget != BUDGET {
        return Err(Refusal::Rejected {
            code: BUDGET_FIXED.into(),
        });
    }
    context_rows::save_settings(host, project, order, version)
}
