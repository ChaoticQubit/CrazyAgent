use alloc::borrow::ToOwned;
use alloc::string::String;
use sdk::generated::model::{ModelUsage, MoneySettings, UsageTable};
use sdk::generated::model_store::{self, ModelSumRows};
use sdk::{Host, Refusal};

use crate::serve::{HOUR_MS, NANOS_PER_CENT};

/// Every dollar and spending choice with its values, the first the value before a save.
const CHOICES: [(&str, &[&str]); 6] = [
    ("main_number", &["dollars", "tokens"]),
    ("prices", &["bundled", "off"]),
    ("project_limits", &["hidden", "shown"]),
    ("spend_confirm", &["confirm_each", "one_click", "off"]),
    ("all_limited", &["notice", "no_hint", "auto_spend"]),
    (
        "resets_source",
        &["off", "through_claude_code", "as_claude_code"],
    ),
];

/// The longest project name usage rows keep, in bytes.
const PROJECT_BYTES_MAX: usize = 128;

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// The stored choices, each at its first value before a save. Input: the host. Output:
/// the choices, or the refusal.
pub fn money(host: &dyn Host) -> Result<MoneySettings, Refusal> {
    let settings = model_store::settings(host)?.items;
    let read = |at: usize| {
        let (field, values) = CHOICES[at];
        settings
            .iter()
            .find(|setting| setting.key == field && values.contains(&setting.value.as_str()))
            .map_or(values[0], |setting| setting.value.as_str())
            .to_owned()
    };
    Ok(MoneySettings {
        main_number: read(0),
        prices: read(1),
        project_limits: read(2),
        spend_confirm: read(3),
        all_limited: read(4),
        resets_source: read(5),
    })
}

/// Stores one choice and leaves the others. Inputs: the host, the field and its value.
/// Output: nothing, `money_choice_invalid` or the refusal.
pub fn set_money(host: &dyn Host, field: String, value: String) -> Result<(), Refusal> {
    let known = CHOICES
        .iter()
        .any(|(name, values)| *name == field && values.contains(&value.as_str()));
    if !known {
        return Err(rejected("money_choice_invalid"));
    }
    model_store::set_setting(host, field, Some(value))
}

/// The usage of each account and model since the start of the hour holding `since_ms`.
/// Cost is 0 while prices are off. Inputs: the host and the start. Output: the rows, or
/// the refusal.
pub fn usage_table(host: &dyn Host, since_ms: u64) -> Result<UsageTable, Refusal> {
    let priced = money(host)?.prices != "off";
    let sums = model_store::usage_table(host, since_ms - since_ms % HOUR_MS)?;
    Ok(table(sums, priced))
}

/// [`usage_table`] of one project's rows alone. Inputs: the host, the project and the
/// start. Output: the rows, `usage_project_invalid` for a name that is empty or too long,
/// or the refusal.
pub fn project_usage(
    host: &dyn Host,
    project: String,
    since_ms: u64,
) -> Result<UsageTable, Refusal> {
    if project.is_empty() || project.len() > PROJECT_BYTES_MAX {
        return Err(rejected("usage_project_invalid"));
    }
    let priced = money(host)?.prices != "off";
    let sums = model_store::project_usage(host, project, since_ms - since_ms % HOUR_MS)?;
    Ok(table(sums, priced))
}

/// The stored sums as the usage table. Inputs: the sums and whether prices are on. Output:
/// the table, input tokens counting cache reads and writes.
fn table(sums: ModelSumRows, priced: bool) -> UsageTable {
    UsageTable {
        rows: sums
            .rows
            .into_iter()
            .map(|row| ModelUsage {
                account: row.account,
                model: row.model,
                input_tokens: row
                    .input
                    .saturating_add(row.cache_read)
                    .saturating_add(row.cache_write),
                output_tokens: row.output,
                cents: match priced {
                    true => row.cost_nanos / NANOS_PER_CENT,
                    false => 0,
                },
            })
            .collect(),
        more: sums.more,
    }
}

/// Sets or clears the owner's reset time of one account's window. Inputs: the host, the
/// account, `five_hour` or `weekly` and the time. Output: nothing,
/// `usage_window_invalid`, `account_not_found` or the refusal.
pub fn set_reset(
    host: &dyn Host,
    account: u64,
    window: String,
    at_ms: Option<u64>,
) -> Result<(), Refusal> {
    if !matches!(window.as_str(), "five_hour" | "weekly") {
        return Err(rejected("usage_window_invalid"));
    }
    match model_store::set_reset(host, account, window, at_ms)? {
        true => Ok(()),
        false => Err(rejected("account_not_found")),
    }
}
