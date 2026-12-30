use kernel_storage::StorageError;
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use sdk::Refusal;
use sdk::generated::model_rows::{
    self, AccountRow, AccountRowPage, CandidateRow, ChoiceRows, Limits, Pin, Strategy, UsageSums,
    Window,
};

pub(crate) mod first_pool;
mod prices;
pub mod record;
#[cfg(test)]
mod record_tests;
/// The stored ledger of free reset spends.
pub(crate) mod spend_ledger;
mod store;
#[cfg(test)]
mod tests;

/// The plugin the `model_rows.*` calls answer; every other caller is refused.
pub const PLUGIN: &str = "model-access";

/// The page sizes `model_rows.accounts` takes.
pub const LIMITS: core::ops::RangeInclusive<u16> = 1..=32;

/// The most candidates one choice read answers.
pub const CANDIDATES_MAX: usize = 64;

/// The model access tables: accounts, their limit windows, pools with their ordered members
/// and projects, strategy and plan settings and hourly usage sums. `model_first_pool` holds a
/// row once the host has made its pool or the owner has deleted one, and `model_signed_out`
/// the accounts whose sign-in held and is gone.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS model_accounts (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    provider TEXT NOT NULL,
    method TEXT NOT NULL,
    name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 384),
    url TEXT,
    model TEXT NOT NULL,
    keyed INTEGER NOT NULL CHECK(keyed IN (0,1)),
    signed_in INTEGER NOT NULL DEFAULT 0 CHECK(signed_in IN (0,1)),
    rank INTEGER CHECK(rank BETWEEN 0 AND 65535),
    reserve_percent INTEGER NOT NULL DEFAULT 0 CHECK(reserve_percent BETWEEN 0 AND 100),
    pin TEXT CHECK(pin IN ('use_last','never_use')),
    five_used REAL, five_resets INTEGER,
    week_used REAL, week_resets INTEGER,
    five_reset_override INTEGER, week_reset_override INTEGER
);
CREATE TABLE IF NOT EXISTS model_pools (
    id TEXT PRIMARY KEY CHECK(length(id) BETWEEN 1 AND 128),
    name TEXT NOT NULL,
    strategy TEXT,
    fallback INTEGER NOT NULL DEFAULT 0 CHECK(fallback IN (0,1)),
    quota TEXT NOT NULL DEFAULT 'bounded_attempt'
);
CREATE TABLE IF NOT EXISTS model_pool_members (
    pool TEXT NOT NULL, position INTEGER NOT NULL, account INTEGER NOT NULL,
    PRIMARY KEY(pool, position), UNIQUE(pool, account)
);
CREATE TABLE IF NOT EXISTS model_pool_projects (
    pool TEXT NOT NULL, project TEXT NOT NULL, PRIMARY KEY(pool, project)
);
CREATE TABLE IF NOT EXISTS model_first_pool (one INTEGER PRIMARY KEY CHECK(one=1));
CREATE TABLE IF NOT EXISTS model_signed_out (account INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS model_settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS model_usage (
    account INTEGER NOT NULL, hour_ms INTEGER NOT NULL, project TEXT NOT NULL, model TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, cost_nanos INTEGER NOT NULL,
    PRIMARY KEY(account, hour_ms, project, model)
);
CREATE TABLE IF NOT EXISTS model_limit_polls (
    account INTEGER PRIMARY KEY, five_used REAL, five_resets INTEGER,
    week_used REAL, week_resets INTEGER, code TEXT
);
CREATE TABLE IF NOT EXISTS model_limit_reads (
    account INTEGER PRIMARY KEY, read_ms INTEGER, tried_ms INTEGER,
    next_ms INTEGER NOT NULL DEFAULT 0, asked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS model_reset_counts (
    account INTEGER PRIMARY KEY, count INTEGER NOT NULL, expires_ms INTEGER,
    read_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS model_reset_spends (
    id INTEGER PRIMARY KEY AUTOINCREMENT, account INTEGER NOT NULL, key TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('confirmed','one_click','auto')),
    state TEXT NOT NULL CHECK(state IN ('queued','sent','unknown','settled')),
    tries INTEGER NOT NULL DEFAULT 0, held INTEGER, outcome TEXT,
    requested_ms INTEGER NOT NULL, sent_ms INTEGER, settled_ms INTEGER,
    pool TEXT, window_ms INTEGER
);
CREATE UNIQUE INDEX IF NOT EXISTS model_reset_spends_open
    ON model_reset_spends(account) WHERE state<>'settled';
CREATE TABLE IF NOT EXISTS model_key_steps (
    account INTEGER PRIMARY KEY, step TEXT NOT NULL CHECK(step IN ('save','forget'))
);
CREATE TABLE IF NOT EXISTS model_usage_seen (
    account INTEGER NOT NULL, session TEXT NOT NULL, item TEXT NOT NULL,
    input INTEGER NOT NULL, output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL, cache_write INTEGER NOT NULL, cost_nanos INTEGER NOT NULL,
    PRIMARY KEY(account, session, item)
);
CREATE INDEX IF NOT EXISTS model_usage_seen_item ON model_usage_seen(session, item);";

/// Makes the model access tables in the host store when it has none. Input: the store's
/// writer.
///
/// # Errors
///
/// `host_store_schema` when a table cannot be made.
pub fn initialize(db: &Connection) -> Result<(), StorageError> {
    db.execute_batch(SCHEMA)
        .map_err(|_| StorageError("host_store_schema".to_owned()))
}

/// A refusal of the call itself with `code`. Input: the code. Output: the refusal.
fn rejected(code: &str) -> Refusal {
    Refusal::Rejected { code: code.into() }
}

/// A store failure with a fixed code, so no SQLite text reaches a plugin. Output: it.
fn failed(_: rusqlite::Error) -> Refusal {
    Refusal::Failed {
        code: "model_rows_store".into(),
    }
}

/// A stored integer as an unsigned one, 0 for a negative value. Input: it. Output: it.
fn unsigned(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// A caller's id as a stored integer. Input: it. Output: it, or `model_rows_reading`.
fn signed(value: u64) -> Result<i64, Refusal> {
    i64::try_from(value).map_err(|_| rejected("model_rows_reading"))
}

/// The pin a stored word names. Input: the word. Output: the pin, or none.
fn pin(word: Option<String>) -> Option<Pin> {
    match word.as_deref() {
        Some("use_last") => Some(Pin::UseLast),
        Some("never_use") => Some(Pin::NeverUse),
        _ => None,
    }
}

/// The refusal of a choice for a project in no pool.
pub(crate) const NO_POOL: &str = "model_rows_pool";

/// The strategy a stored word names, use-it-or-lose-it for any other. Input: the word.
/// Output: the strategy.
fn strategy(word: Option<&str>) -> Strategy {
    match word {
        Some("manual_rank") => Strategy::ManualRank,
        Some("balanced") => Strategy::Balanced,
        _ => Strategy::UseItOrLoseIt,
    }
}

/// Whether work of a harness can run on an account of a provider and sign-in method.
/// Inputs: the harness, the provider and the method. Output: the answer.
fn fits(harness: &str, provider: &str, method: &str) -> bool {
    let native = method == "subscription";
    match harness {
        "claude-code" => matches!(provider, "claude" | "anthropic_api"),
        "codex" => matches!(
            provider,
            "chatgpt" | "openai_api" | "openrouter" | "openai_compatible" | "local"
        ),
        "gemini-cli" => provider == "gemini",
        "rcli" => !native && provider != "gemini",
        _ => false,
    }
}

/// The limit windows of one account row read from column 5 on, none when it holds none.
/// Input: the row. Output: the limits.
fn limits(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Limits>> {
    let window = |used: usize, resets: usize| -> rusqlite::Result<Option<Window>> {
        let percent: Option<f64> = row.get(used)?;
        let resets_at: Option<i64> = row.get(resets)?;
        Ok(percent
            .filter(|percent| percent.is_finite())
            .map(|percent| Window {
                used_percent_bits: percent.to_bits(),
                resets_at_ms: resets_at.map(unsigned),
            }))
    };
    let five_hour = window(5, 6)?;
    let weekly = window(7, 8)?;
    let five_over: Option<i64> = row.get(9)?;
    let week_over: Option<i64> = row.get(10)?;
    let polled_five_hour = window(16, 17)?;
    let polled_weekly = window(18, 19)?;
    let held = [five_hour, weekly, polled_five_hour, polled_weekly]
        .iter()
        .any(Option::is_some);
    Ok(
        (held || five_over.is_some() || week_over.is_some()).then(|| Limits {
            five_hour,
            weekly,
            polled_five_hour,
            polled_weekly,
            five_hour_reset_override_ms: five_over.map(unsigned),
            weekly_reset_override_ms: week_over.map(unsigned),
        }),
    )
}

/// The columns of `model_accounts` the reads share: what [`limits`] reads starts at 5.
const COLUMNS: &str = "a.seq, a.provider, a.method, a.reserve_percent, a.pin,
    a.five_used, a.five_resets, a.week_used, a.week_resets,
    a.five_reset_override, a.week_reset_override, a.name, a.signed_in, a.keyed, a.model, a.rank,
    (SELECT five_used FROM model_limit_polls p WHERE p.account=a.seq),
    (SELECT five_resets FROM model_limit_polls p WHERE p.account=a.seq),
    (SELECT week_used FROM model_limit_polls p WHERE p.account=a.seq),
    (SELECT week_resets FROM model_limit_polls p WHERE p.account=a.seq)";

/// Leaves out of a read of `model_accounts a` every account whose key is still being saved
/// or removed.
const SETTLED: &str = "a.seq NOT IN (SELECT account FROM model_key_steps)";

/// The accounts of `model_accounts a` whose provider is asked for limits.
pub(crate) const POLLED: &str =
    "a.method='subscription' AND a.signed_in=1 AND a.provider IN ('claude','chatgpt')";

/// Records whether a subscription account's sign-in holds, and with a sign-in makes the first
/// pool when it is due, or fills it when the account's first sign-in calls for that, in one
/// write; any other account is left as it is. What was read and what is still open belong to
/// the sign-in before, so both end here. Inputs: a writing
/// connection, the account and whether it does.
///
/// # Errors
///
/// `model_rows_store` when the store refuses, which keeps nothing of the write.
pub fn record_sign_in(db: &Connection, account: u64, signed_in: bool) -> Result<(), Refusal> {
    let account = signed(account)?;
    let tx = Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(failed)?;
    tx.execute("DELETE FROM model_limit_polls WHERE account=?1", [account])
        .map_err(failed)?;
    tx.execute(
        "UPDATE model_limit_reads SET read_ms=NULL, tried_ms=NULL, asked=0 WHERE account=?1",
        [account],
    )
    .map_err(failed)?;
    spend_ledger::sign_in_over(&tx, account).map_err(failed)?;
    if !signed_in {
        tx.execute(
            "INSERT OR IGNORE INTO model_signed_out SELECT seq FROM model_accounts
             WHERE seq=?1 AND signed_in=1 AND method='subscription'",
            [account],
        )
        .map_err(failed)?;
    }
    let arrives: bool = signed_in
        && tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM model_accounts
                 WHERE seq=?1 AND signed_in=0 AND method='subscription'
                 AND seq NOT IN (SELECT account FROM model_signed_out))",
                [account],
                |row| row.get(0),
            )
            .map_err(failed)?;
    tx.execute(
        "UPDATE model_accounts SET signed_in=?2 WHERE seq=?1 AND method='subscription'",
        params![account, signed_in],
    )
    .map_err(failed)?;
    if arrives {
        first_pool::arrive(&tx, account)?;
    } else if signed_in {
        first_pool::make(&tx)?;
    }
    tx.commit().map_err(failed)
}

/// The model access rows of one host call over its transaction and the wall clock.
pub struct ModelRows<'t> {
    db: &'t Connection,
    now_ms: u64,
}

impl<'t> ModelRows<'t> {
    /// The rows over a call's transaction. Inputs: the connection the call's transaction
    /// is open on and the time now in milliseconds. Output: the provider.
    pub fn new(db: &'t Connection, now_ms: u64) -> Self {
        Self { db, now_ms }
    }

    /// Refuses every plugin but model access. Input: the caller. Output: nothing, or
    /// `model_rows_caller`.
    fn admit(caller: &str) -> Result<(), Refusal> {
        match caller == PLUGIN {
            true => Ok(()),
            false => Err(rejected("model_rows_caller")),
        }
    }

    /// One stored setting. Input: its key. Output: its value, or none.
    fn setting(&self, key: &str) -> Result<Option<String>, Refusal> {
        let mut stored = self
            .db
            .prepare("SELECT value FROM model_settings WHERE key=?1")
            .map_err(failed)?;
        let mut rows = stored.query([key]).map_err(failed)?;
        let row = rows.next().map_err(failed)?;
        row.map(|row| row.get(0)).transpose().map_err(failed)
    }
}

impl model_rows::Provide for ModelRows<'_> {
    fn accounts(
        &self,
        caller: &'static str,
        after: Option<u64>,
        limit: u16,
    ) -> Result<AccountRowPage, Refusal> {
        Self::admit(caller)?;
        if !LIMITS.contains(&limit) {
            return Err(rejected("model_rows_limit"));
        }
        let after = signed(after.unwrap_or(0))?;
        let sql = format!(
            "SELECT {COLUMNS} FROM model_accounts a WHERE a.seq > ?1 AND {SETTLED}
             ORDER BY a.seq LIMIT ?2"
        );
        let mut statement = self.db.prepare(&sql).map_err(failed)?;
        let mut rows = statement
            .query_map(params![after, i64::from(limit) + 1], |row| {
                let seq = unsigned(row.get(0)?);
                Ok(AccountRow {
                    seq,
                    id: seq.to_string(),
                    provider: row.get(1)?,
                    name: row.get(11)?,
                    signed_in: row.get::<_, bool>(12)? || row.get::<_, bool>(13)?,
                    reserve_percent: row.get(3)?,
                    pin: pin(row.get(4)?),
                    limits: limits(row)?,
                })
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        let more = rows.len() > usize::from(limit);
        rows.truncate(usize::from(limit));
        Ok(AccountRowPage {
            rows,
            more,
            now_ms: self.now_ms,
        })
    }

    fn choice(
        &self,
        caller: &'static str,
        harness: String,
        project: Option<String>,
    ) -> Result<ChoiceRows, Refusal> {
        Self::admit(caller)?;
        let project = project.ok_or_else(|| rejected("model_rows_project"))?;
        if !["claude-code", "codex", "gemini-cli", "rcli"].contains(&harness.as_str()) {
            return Err(rejected("model_rows_harness"));
        }
        let pooled: Option<Option<String>> = self
            .db
            .query_row(
                "SELECT p.strategy FROM model_pools p JOIN model_pool_projects j ON j.pool=p.id
                 WHERE j.project=?1 ORDER BY p.strategy IS NULL, p.id LIMIT 1",
                [&project],
                |row| row.get(0),
            )
            .optional()
            .map_err(failed)?;
        let pool_strategy = pooled.ok_or_else(|| rejected(NO_POOL))?;
        let own = self.setting(&format!("project_strategy:{project}"))?;
        let chosen = match own.or(pool_strategy) {
            Some(word) => Some(word),
            None => self.setting("app_strategy")?,
        };
        let sql = format!(
            "SELECT {COLUMNS} FROM model_pool_projects j
             JOIN model_pool_members m ON m.pool=j.pool
             JOIN model_accounts a ON a.seq=m.account
             WHERE j.project=?1 AND {SETTLED} ORDER BY j.pool, m.position"
        );
        let mut statement = self.db.prepare(&sql).map_err(failed)?;
        let mut found = statement.query([&project]).map_err(failed)?;
        let mut candidates: Vec<CandidateRow> = Vec::new();
        while let Some(row) = found.next().map_err(failed)? {
            let seq = unsigned(row.get(0).map_err(failed)?);
            let provider: String = row.get(1).map_err(failed)?;
            let method: String = row.get(2).map_err(failed)?;
            let usable = row.get::<_, bool>(12).map_err(failed)?
                || row.get::<_, bool>(13).map_err(failed)?
                || method == "url";
            if !usable
                || !fits(&harness, &provider, &method)
                || candidates.iter().any(|known| known.seq == seq)
            {
                continue;
            }
            if candidates.len() == CANDIDATES_MAX {
                return Err(rejected("model_rows_candidates"));
            }
            candidates.push(CandidateRow {
                seq,
                model: row.get(14).map_err(failed)?,
                rank: row.get(15).map_err(failed)?,
                reserve_percent: row.get(3).map_err(failed)?,
                pin: pin(row.get(4).map_err(failed)?),
                limits: limits(row).map_err(failed)?,
                paused: false,
            });
        }
        Ok(ChoiceRows {
            strategy: strategy(chosen.as_deref()),
            now_ms: self.now_ms,
            candidates,
        })
    }

    fn usage(
        &self,
        caller: &'static str,
        account: u64,
        since_ms: u64,
    ) -> Result<UsageSums, Refusal> {
        Self::admit(caller)?;
        self.db
            .query_row(
                "SELECT COALESCE(SUM(input),0), COALESCE(SUM(output),0),
                        COALESCE(SUM(cache_read),0), COALESCE(SUM(cache_write),0),
                        COALESCE(SUM(cost_nanos),0)
                 FROM model_usage WHERE account=?1 AND hour_ms>=?2",
                params![signed(account)?, signed(since_ms)?],
                |row| {
                    Ok(UsageSums {
                        input: unsigned(row.get(0)?),
                        output: unsigned(row.get(1)?),
                        cache_read: unsigned(row.get(2)?),
                        cache_write: unsigned(row.get(3)?),
                        cost_nanos: unsigned(row.get(4)?),
                    })
                },
            )
            .map_err(failed)
    }
}
