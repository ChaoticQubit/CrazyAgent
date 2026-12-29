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

/// The choices that let a reset be used with less asking, stored only by the confirmed verb.
const LOOSE: [(&str, &str); 2] = [
    ("spend_confirm", "one_click"),
    ("all_limited", "auto_spend"),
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

/// Stores one of the two looser spend choices, after the owner's confirm. Inputs: the host,
/// the field and its value. Output: nothing, `money_choice_invalid` or the refusal.
pub fn allow_spend(host: &dyn Host, field: String, value: String) -> Result<(), Refusal> {
    if !LOOSE.contains(&(field.as_str(), value.as_str())) {
        return Err(rejected("money_choice_invalid"));
    }
    model_store::set_setting(host, field, Some(value))
}

/// Stores one choice and leaves the others. Inputs: the host, the field and its value.
/// Output: nothing, `money_choice_invalid`, `money_needs_owner` or the refusal.
pub fn set_money(host: &dyn Host, field: String, value: String) -> Result<(), Refusal> {
    if LOOSE.contains(&(field.as_str(), value.as_str())) {
        return Err(rejected("money_needs_owner"));
    }
    let known = CHOICES
        .iter()
        .any(|(name, values)| *name == field && values.contains(&value.as_str()));
    if !known {
        return Err(rejected("money_choice_invalid"));
    }
    let reread = field == "resets_source";
    model_store::set_setting(host, field, Some(value))?;
    if reread {
        let _read_later_if_not_now = model_store::ask_limits(host);
    }
    Ok(())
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

/// The stored sums as the usage table. A sum with tokens and no cost is a model with no
/// price, and its tokens are counted as unpriced. Inputs: the sums and whether prices are on.
/// Output: the table, input tokens counting cache reads and writes.
fn table(sums: ModelSumRows, priced: bool) -> UsageTable {
    UsageTable {
        rows: sums
            .rows
            .into_iter()
            .map(|row| {
                let input_tokens = row
                    .input
                    .saturating_add(row.cache_read)
                    .saturating_add(row.cache_write);
                ModelUsage {
                    account: row.account,
                    model: row.model,
                    input_tokens,
                    output_tokens: row.output,
                    cents: match priced {
                        true => row.cost_nanos / NANOS_PER_CENT,
                        false => 0,
                    },
                    unpriced_tokens: match priced && row.cost_nanos == 0 {
                        true => input_tokens.saturating_add(row.output),
                        false => 0,
                    },
                }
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

#[cfg(test)]
mod tests {
    use super::table;
    use alloc::borrow::ToOwned;
    use alloc::vec;
    use alloc::vec::Vec;
    use sdk::generated::model_store::{ModelSumRows, ModelSums};

    fn sums(cost_nanos: u64) -> ModelSumRows {
        ModelSumRows {
            rows: vec![ModelSums {
                account: 1,
                model: "m".to_owned(),
                input: 1,
                output: 2,
                cache_read: 3,
                cache_write: 4,
                cost_nanos,
            }],
            more: false,
        }
    }

    fn unpriced(cost_nanos: u64, priced: bool) -> Vec<u64> {
        let rows = table(sums(cost_nanos), priced).rows;
        rows.iter().map(|row| row.unpriced_tokens).collect()
    }

    #[test]
    fn only_tokens_with_no_cost_count_as_unpriced_while_prices_are_on() {
        assert_eq!(unpriced(0, true), [10]);
        assert_eq!(unpriced(1, true), [0]);
        assert_eq!(unpriced(0, false), [0]);
    }
}
