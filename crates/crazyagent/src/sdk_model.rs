use std::cell::Cell;
use std::path::Path;

use crate::config::{ModelAccess, ModelAuthentication};
use crate::engine::EngineError;
use crate::engine::owner::Admission;
use crate::protocol::{CredentialRef, ProjectId};
use crate::scheduling::{AccountPlan, Choice, Pin, Strategy};
use crate::storage::accounts::{self, Listed};
use crate::team::{Accounts, TeamReach};
use crate::usage::{AccountLimits, LimitWindow};
use rusqlite::Transaction;
use sdk::Refusal;
use sdk::generated::model_rows::{
    self, AccountRow, AccountRowPage, CandidateRow, ChoiceRows, UsageSums,
};

/// The plugin the `model_rows.*` reads answer; every other caller is refused.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) const MODEL_ACCESS_PLUGIN: &str = "model-access";

/// The page sizes `model_rows.accounts` takes, the bound of the bus account page.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
const LIMITS: std::ops::RangeInclusive<u16> = 1..=32;

/// The most candidates one choice hands the plugin, the SDK's list bound.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
const CANDIDATES_MAX: usize = sdk::LIST_ITEMS_MAX;

/// The length of one usage hour, the step a usage read rounds its start down to.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
const HOUR_MS: u64 = 3_600_000;

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// An engine error as the bus failure it crosses as. Input: the error. Output: the
/// refusal carrying its code.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn failed(error: EngineError) -> Refusal {
    Refusal::Failed { code: error.0 }
}

/// One usage window as it crosses the bus: the used percent as its exact bits and the
/// reset time as two's complement, both read back losslessly by the plugin. Input: the
/// window. Output: the row window, or `model_rows_reading` for a used percent that is not
/// a finite number.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn window(window: LimitWindow) -> Result<model_rows::Window, Refusal> {
    if !window.used_percent.is_finite() {
        return Err(rejected("model_rows_reading"));
    }
    let row = model_rows::Window {
        used_percent_bits: window.used_percent.to_bits(),
        resets_at_ms: window.resets_at_ms.map(|at| at as u64),
    };
    assert_eq!(
        f64::from_bits(row.used_percent_bits).to_bits(),
        window.used_percent.to_bits()
    );
    assert_eq!(row.resets_at_ms.map(|at| at as i64), window.resets_at_ms);
    Ok(row)
}

/// One account's limits as they cross the bus. Input: the limits. Output: the row limits,
/// or the window refusal.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn limits(limits: &AccountLimits) -> Result<model_rows::Limits, Refusal> {
    let at = |value: Option<i64>| value.map(|at| at as u64);
    Ok(model_rows::Limits {
        five_hour: limits.five_hour.map(window).transpose()?,
        weekly: limits.weekly.map(window).transpose()?,
        polled_five_hour: limits.polled_five_hour.map(window).transpose()?,
        polled_weekly: limits.polled_weekly.map(window).transpose()?,
        five_hour_reset_override_ms: at(limits.five_hour_reset_override_ms),
        weekly_reset_override_ms: at(limits.weekly_reset_override_ms),
    })
}

/// The owner's pin as it crosses the bus. Input: the pin. Output: its mirror.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn pin(pin: Pin) -> model_rows::Pin {
    match pin {
        Pin::UseLast => model_rows::Pin::UseLast,
        Pin::NeverUse => model_rows::Pin::NeverUse,
    }
}

/// The strategy as it crosses the bus. Input: the strategy. Output: its mirror.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn strategy(strategy: Strategy) -> model_rows::Strategy {
    match strategy {
        Strategy::UseItOrLoseIt => model_rows::Strategy::UseItOrLoseIt,
        Strategy::ManualRank => model_rows::Strategy::ManualRank,
        Strategy::Balanced => model_rows::Strategy::Balanced,
    }
}

/// Whether a listed account can take work as stored state reads it: managed or OAuth
/// when its sign-in passes the launch check, API key when not rejected and its key file
/// exists (a stat, never an open, so not that the key is valid), keyless unless rejected.
/// Only a T2 plugin's `model.*` call (phase 4) reaches it outside the tests. Inputs: the
/// engine root and the listed account. Output: the answer.
#[cfg_attr(not(test), expect(dead_code))]
fn signed_in(root: &Path, listed: &Listed) -> Result<bool, EngineError> {
    Ok(match &listed.connection.auth {
        ModelAuthentication::NativeManaged { .. } | ModelAuthentication::Oauth { .. } => {
            listed.launchable
        }
        ModelAuthentication::ApiKey { credential_ref } => {
            !listed.rejected
                && accounts::key_saved_in(root, accounts::ACCOUNT_KEYS, credential_ref)?
        }
        ModelAuthentication::None {} => !listed.rejected,
    })
}

/// The clock as it crosses the bus. Input: the clock. Output: its bits as `u64`.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
fn clock(now_ms: i64) -> u64 {
    let bits = now_ms as u64;
    assert_eq!(bits as i64, now_ms);
    bits
}

/// The `model_rows.*` provider for one read: it answers only the model access plugin,
/// runs every read in the caller's transaction against stored state and counts each call
/// it serves. It never reads a key, a live worker or the in-memory sign-in check.
/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
pub(crate) struct RowsProvider<'t, 'c, 'a> {
    tx: &'t Transaction<'c>,
    access: &'a ModelAccess,
    admission: &'a Admission,
    root: &'a Path,
    now_ms: i64,
    calls: Cell<u32>,
}

/// Outside the tests only a T2 plugin's `model.*` call (phase 4) reaches it.
#[cfg_attr(not(test), expect(dead_code))]
impl<'t, 'c, 'a> RowsProvider<'t, 'c, 'a> {
    /// A provider that has served no call. Inputs: the read transaction, the model access
    /// catalog, the admitted owner, the engine root and the clock. Output: it.
    pub(crate) fn new(
        tx: &'t Transaction<'c>,
        access: &'a ModelAccess,
        admission: &'a Admission,
        root: &'a Path,
        now_ms: i64,
    ) -> Self {
        assert!(now_ms >= 0);
        Self {
            tx,
            access,
            admission,
            root,
            now_ms,
            calls: Cell::new(0),
        }
    }

    /// How many calls this provider served. Output: the count.
    pub(crate) fn calls(&self) -> u32 {
        self.calls.get()
    }

    /// Refuses any caller but model access and counts the call. Input: the caller.
    /// Output: nothing, or `model_rows_caller`.
    fn admit(&self, caller: &'static str) -> Result<(), Refusal> {
        if caller != MODEL_ACCESS_PLUGIN {
            return Err(rejected("model_rows_caller"));
        }
        self.calls.set(self.calls.get().saturating_add(1));
        Ok(())
    }

    /// The owner's plan and the stored limits of one account. Inputs: the schedule and
    /// the account. Output: the reserve, the pin and the row limits, or the refusal.
    fn plan_of(
        &self,
        plan: AccountPlan,
        account: &CredentialRef,
    ) -> Result<(u16, Option<model_rows::Pin>, Option<model_rows::Limits>), Refusal> {
        assert!(plan.reserve_percent <= 100);
        let found = crate::usage::limits(self.tx, account).ok().flatten();
        let limits = found.as_ref().map(limits).transpose()?;
        Ok((u16::from(plan.reserve_percent), plan.pin.map(pin), limits))
    }
}

impl model_rows::Provide for RowsProvider<'_, '_, '_> {
    /// Serves one page of registered accounts in `accounts.seq` order past `after`, each
    /// with its sign-in state, plan and stored limits. Inputs: the caller, the seq to read
    /// past, bound as a query value, and the page size, 1 to 32, refused before any read.
    /// Output: the page with the clock, or the refusal.
    fn accounts(
        &self,
        caller: &'static str,
        after: Option<u64>,
        limit: u16,
    ) -> Result<AccountRowPage, Refusal> {
        self.admit(caller)?;
        if !LIMITS.contains(&limit) {
            return Err(rejected("model_rows_limit"));
        }
        let after = i64::try_from(after.unwrap_or(0)).map_err(|_| rejected("model_rows_cursor"))?;
        assert!(LIMITS.contains(&limit));
        let (page, more) = accounts::registered_page(
            self.tx,
            self.admission,
            self.access,
            after,
            usize::from(limit),
        )
        .map_err(failed)?;
        let schedule = crate::scheduling::load(self.tx).map_err(failed)?;
        let mut rows = Vec::with_capacity(page.len());
        for (seq, listed) in page {
            let (reserve_percent, pin, limits) =
                self.plan_of(schedule.plan(&listed.connection.id), &listed.connection.id)?;
            rows.push(AccountRow {
                seq,
                signed_in: signed_in(self.root, &listed).map_err(failed)?,
                id: listed.connection.id.as_str().to_owned(),
                provider: listed.connection.provider.as_str().to_owned(),
                name: listed.details.name,
                reserve_percent,
                pin,
                limits,
            });
        }
        assert!(rows.len() <= usize::from(limit));
        assert!(rows.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        Ok(AccountRowPage {
            rows,
            more,
            now_ms: clock(self.now_ms),
        })
    }

    /// Serves the account choice for a harness in a project from stored state: the pool
    /// members the harness can run on, registered, whose stored sign-in passes, each with
    /// its plan, limits and whether a rate limit paused it. Inputs: the caller, the
    /// harness and the project, `model_rows_project` with none before any read. Output:
    /// the strategy, the clock and the candidates in pool order, or the refusal.
    fn choice(
        &self,
        caller: &'static str,
        harness: String,
        project: Option<String>,
    ) -> Result<ChoiceRows, Refusal> {
        self.admit(caller)?;
        let Some(project) = project else {
            return Err(rejected("model_rows_project"));
        };
        let project = ProjectId::new(project).map_err(|_| rejected("model_rows_project"))?;
        let launch =
            crate::team::launch_harness(&harness).ok_or_else(|| rejected("model_rows_harness"))?;
        let Accounts::Usable(usable) =
            crate::team::eligible_accounts(self.access, &project, launch)
        else {
            return Err(rejected("model_rows_pool"));
        };
        let pools: Vec<&CredentialRef> = self
            .access
            .pools
            .iter()
            .filter(|pool| {
                pool.projects
                    .iter()
                    .any(|id| id.as_str() == project.as_str())
            })
            .map(|pool| &pool.id)
            .collect();
        let choice = Choice::read(
            self.tx,
            self.access,
            Some(project.as_str()),
            &pools,
            self.now_ms,
        )
        .map_err(failed)?;
        let paused =
            crate::scheduling::paused_accounts(self.tx, &project, self.now_ms).map_err(failed)?;
        let mut candidates = Vec::new();
        for account in usable {
            let Some(connection) = self
                .access
                .connections
                .iter()
                .find(|c| c.id == account.connection)
            else {
                continue;
            };
            let passes = match account.reach {
                TeamReach::Endpoint { .. } => true,
                TeamReach::Managed { .. } => {
                    accounts::launch_state(self.tx, self.admission, connection)
                        .map_err(failed)?
                        .2
                }
            };
            let Some((seq, _)) =
                accounts::registered(self.tx, &account.connection).map_err(failed)?
            else {
                continue;
            };
            let seq = u64::try_from(seq).map_err(|_| rejected("model_rows_reading"))?;
            if !passes {
                continue;
            }
            if candidates.len() == CANDIDATES_MAX {
                return Err(rejected("model_rows_candidates"));
            }
            let plan = choice.schedule.plan(&account.connection);
            assert!(plan.reserve_percent <= 100);
            candidates.push(CandidateRow {
                seq,
                model: connection.model.id.clone(),
                rank: plan.rank,
                reserve_percent: u16::from(plan.reserve_percent),
                pin: plan.pin.map(pin),
                limits: choice
                    .limits
                    .get(&account.connection)
                    .map(limits)
                    .transpose()?,
                paused: paused.contains(&account.connection),
            });
        }
        assert!(candidates.len() <= CANDIDATES_MAX);
        Ok(ChoiceRows {
            strategy: strategy(choice.strategy),
            now_ms: clock(self.now_ms),
            candidates,
        })
    }

    /// Serves one account's usage since the start of the hour holding `since_ms`, read
    /// through the usage report's own read. Inputs: the caller, the account seq and the
    /// start. Output: the sums, zero before any usage, `model_rows_account` for a seq no
    /// registered account holds, or the refusal.
    fn usage(
        &self,
        caller: &'static str,
        account: u64,
        since_ms: u64,
    ) -> Result<UsageSums, Refusal> {
        self.admit(caller)?;
        let id = accounts::id_of(self.tx, account)
            .map_err(failed)?
            .ok_or_else(|| rejected("model_rows_account"))?;
        let hour = since_ms - since_ms % HOUR_MS;
        let hour = i64::try_from(hour).map_err(|_| rejected("model_rows_since"))?;
        let row = crate::usage::report::account_row(self.tx, &id, hour).map_err(failed)?;
        Ok(row.map_or(
            UsageSums {
                input: 0,
                output: 0,
                cache_read: 0,
                cache_write: 0,
                cost_nanos: 0,
            },
            |row| UsageSums {
                input: row.tokens.input,
                output: row.tokens.output,
                cache_read: row.tokens.cache_read,
                cache_write: row.tokens.cache_write,
                cost_nanos: u64::try_from(row.cost_nanos).unwrap_or(0),
            },
        ))
    }
}

/// Runs one call of a bundled plugin through the bus with the served `model.*` stem
/// reachable, its `model_rows` reading this transaction's stored state and its refusals
/// in the shipped sink. Its caller is a T2 plugin's `model.*` call (phase 4). Inputs: the
/// transaction, the catalog, the admitted owner, the engine root, the clock, the calling
/// plugin and its call. Output: the call's.
#[expect(dead_code)]
pub(crate) fn serving<T>(
    tx: &Transaction<'_>,
    access: &ModelAccess,
    admission: &Admission,
    root: &Path,
    now_ms: i64,
    caller: &'static str,
    call: impl FnOnce(&dyn sdk::Host) -> T,
) -> T {
    let provider = RowsProvider::new(tx, access, admission, root, now_ms);
    serving_with(
        tx,
        &provider,
        crate::sdk_slice::engine_refusals(),
        caller,
        call,
    )
}

/// The bus behind `serving`, reached outside the tests only through it: the shipped
/// grants and switches, the given refusal sink, every kernel provider absent but
/// `model_rows`, the given reader. Inputs: the transaction, the reader, the sink, the
/// calling plugin and its call. Output: the call's.
#[cfg_attr(not(test), expect(dead_code))]
fn serving_with<T>(
    tx: &Transaction<'_>,
    rows: &RowsProvider<'_, '_, '_>,
    refusals: &crate::sdk_slice::EngineRefusals,
    caller: &'static str,
    call: impl FnOnce(&dyn sdk::Host) -> T,
) -> T {
    let gateway = bus_gateway::Gateway::new(
        crate::sdk_slice::bundled_grants(),
        refusals,
        crate::app_plugins::switches(),
    );
    let editor = crate::sdk_editor::EditorCaps::unregistered(tx);
    let providers = sdk_host::generated::Providers {
        editor: &editor,
        model_rows: rows,
        net: &crate::security_caps::Absent,
        process: &crate::sdk_install::InstallCaps::UNREGISTERED,
        project_rows: &crate::security_caps::Absent,
        sandbox: &crate::security_caps::Absent,
        secrets: &crate::security_caps::Absent,
        settings: &crate::security_caps::Absent,
        service: &crate::security_caps::Absent,
        update: &crate::security_caps::Absent,
    };
    let served = crate::generated_served::served::served();
    let host = sdk_host::generated::Bound::serving(gateway.bind(caller), &providers, &served);
    call(&host)
}

#[cfg(test)]
mod tests;
