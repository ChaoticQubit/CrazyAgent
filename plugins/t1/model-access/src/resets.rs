use alloc::string::String;
use sdk::generated::model::{AccountResets, ResetList};
use sdk::generated::model_store;
use sdk::{Host, Refusal};

/// The one screen a click may come from: the Free resets and Metrics pages.
const CLICKS: &str = "usage-ui";

/// Every account's free resets and latest attempt. Input: the host. Output: them.
pub fn resets(host: &dyn Host) -> Result<ResetList, Refusal> {
    let items = model_store::resets(host)?.items.into_iter();
    Ok(ResetList {
        items: items
            .map(|row| AccountResets {
                account: row.account,
                count: row.count,
                expires_ms: row.expires_ms,
                read_ms: row.read_ms,
                ready: row.ready,
                blocked: row.blocked,
                state: row.state,
                outcome: row.outcome,
                origin: row.origin,
                requested_ms: row.requested_ms,
                settled_ms: row.settled_ms,
            })
            .collect(),
    })
}

/// Uses one reset the owner confirmed on the shell's sheet. Inputs: the host and the account.
pub fn spend(host: &dyn Host, account: u64) -> Result<(), Refusal> {
    model_store::request_reset(host, account, String::from("confirmed"))
}

/// Uses one reset at a click, which the host allows only while the owner chose One click.
/// Inputs: the host, the calling plugin and the account. Output: nothing,
/// `model_spend_caller` for any other caller, or the refusal.
pub fn spend_now(host: &dyn Host, caller: &str, account: u64) -> Result<(), Refusal> {
    if caller != CLICKS {
        return Err(Refusal::Rejected {
            code: "model_spend_caller".into(),
        });
    }
    model_store::request_reset(host, account, String::from("one_click"))
}
