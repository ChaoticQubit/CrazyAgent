use super::{ModelRows, POLLED, SETTLED, failed, rejected, signed, unsigned};
use rusqlite::{OptionalExtension, params};
use sdk::Refusal;
use sdk::generated::model_store::{
    self, LimitReadRow, LimitReadRows, LocalReply, ModelSumRows, ModelSums, NewAccount, PlanRow,
    PlanRows, PoolRow, PoolRows, ResetRows, Setting, Settings, StoredAccount,
};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

/// The most accounts the store keeps.
const ACCOUNTS_MAX: i64 = 1024;

/// The longest one loopback probe takes, connect to last byte.
const PROBE_TIME: Duration = Duration::from_secs(3);

/// The most bytes of a probe's reply, headers and body.
const PROBE_BYTES: usize = 256 * 1024;

impl model_store::Provide for ModelRows<'_> {
    fn account(
        &self,
        caller: &'static str,
        account: u64,
    ) -> Result<Option<StoredAccount>, Refusal> {
        Self::admit(caller)?;
        self.db
            .query_row(
                &format!(
                    "SELECT seq, provider, method, name, url, model, keyed, signed_in
                     FROM model_accounts a WHERE seq=?1 AND {SETTLED}"
                ),
                [signed(account)?],
                |row| {
                    Ok(StoredAccount {
                        seq: unsigned(row.get(0)?),
                        provider: row.get(1)?,
                        method: row.get(2)?,
                        name: row.get(3)?,
                        url: row.get(4)?,
                        model: row.get(5)?,
                        keyed: row.get(6)?,
                        signed_in: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(failed)
    }

    fn insert(&self, caller: &'static str, account: NewAccount) -> Result<u64, Refusal> {
        Self::admit(caller)?;
        let held: i64 = self
            .db
            .query_row("SELECT COUNT(*) FROM model_accounts", [], |row| row.get(0))
            .map_err(failed)?;
        if held >= ACCOUNTS_MAX {
            return Err(rejected("account_limit"));
        }
        self.db
            .execute(
                "INSERT INTO model_accounts(provider,method,name,url,model,keyed,signed_in)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    account.provider,
                    account.method,
                    account.name,
                    account.url,
                    account.model,
                    account.keyed,
                    account.signed_in
                ],
            )
            .map_err(failed)?;
        Ok(unsigned(self.db.last_insert_rowid()))
    }

    fn rename(&self, caller: &'static str, account: u64, name: String) -> Result<bool, Refusal> {
        Self::admit(caller)?;
        self.db
            .execute(
                &format!("UPDATE model_accounts AS a SET name=?2 WHERE seq=?1 AND {SETTLED}"),
                params![signed(account)?, name],
            )
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    fn discard(&self, caller: &'static str, account: u64) -> Result<bool, Refusal> {
        Self::admit(caller)?;
        let account = signed(account)?;
        self.db
            .execute("DELETE FROM model_pool_members WHERE account=?1", [account])
            .map_err(failed)?;
        self.db
            .execute("DELETE FROM model_limit_polls WHERE account=?1", [account])
            .map_err(failed)?;
        self.db
            .execute("DELETE FROM model_limit_reads WHERE account=?1", [account])
            .map_err(failed)?;
        super::spend_ledger::forget(self.db, account).map_err(failed)?;
        self.db
            .execute("DELETE FROM model_signed_out WHERE account=?1", [account])
            .map_err(failed)?;
        self.db
            .execute("DELETE FROM model_accounts WHERE seq=?1", [account])
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    fn probe_local(&self, caller: &'static str, url: String) -> Result<LocalReply, Refusal> {
        Self::admit(caller)?;
        probe(&url)
    }

    fn pools(&self, caller: &'static str) -> Result<PoolRows, Refusal> {
        Self::admit(caller)?;
        Ok(PoolRows {
            pools: self.pool_rows()?,
        })
    }

    fn save_pool(&self, caller: &'static str, pool: PoolRow) -> Result<(), Refusal> {
        Self::admit(caller)?;
        self.replace_pool(&pool)
    }

    fn discard_pool(&self, caller: &'static str, id: String) -> Result<bool, Refusal> {
        Self::admit(caller)?;
        let dropped = self.drop_pool(&id)?;
        if dropped {
            super::first_pool::settle(self.db)?;
        }
        Ok(dropped)
    }

    fn settings(&self, caller: &'static str) -> Result<Settings, Refusal> {
        Self::admit(caller)?;
        Ok(Settings {
            items: self.all_settings()?,
        })
    }

    fn set_setting(
        &self,
        caller: &'static str,
        key: String,
        value: Option<String>,
    ) -> Result<(), Refusal> {
        Self::admit(caller)?;
        self.store_setting(&key, value.as_deref())
    }

    fn plans(&self, caller: &'static str) -> Result<PlanRows, Refusal> {
        Self::admit(caller)?;
        let mut statement = self
            .db
            .prepare(&format!(
                "SELECT seq, rank, reserve_percent, pin FROM model_accounts a
                 WHERE {SETTLED} ORDER BY seq LIMIT 64"
            ))
            .map_err(failed)?;
        let plans = statement
            .query_map([], |row| {
                Ok(PlanRow {
                    account: unsigned(row.get(0)?),
                    rank: row.get(1)?,
                    reserve_percent: row.get(2)?,
                    pin: row.get(3)?,
                })
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        Ok(PlanRows { plans })
    }

    fn usage_table(&self, caller: &'static str, since_ms: u64) -> Result<ModelSumRows, Refusal> {
        Self::admit(caller)?;
        self.sums(None, since_ms)
    }

    fn project_usage(
        &self,
        caller: &'static str,
        project: String,
        since_ms: u64,
    ) -> Result<ModelSumRows, Refusal> {
        Self::admit(caller)?;
        self.sums(Some(&project), since_ms)
    }

    fn limit_reads(&self, caller: &'static str) -> Result<LimitReadRows, Refusal> {
        Self::admit(caller)?;
        let mut statement = self
            .db
            .prepare(&format!(
                "SELECT a.seq, r.read_ms, r.tried_ms, p.code, COALESCE(r.asked,0),
                        COALESCE(r.next_ms,0)
                 FROM model_accounts a LEFT JOIN model_limit_reads r ON r.account=a.seq
                 LEFT JOIN model_limit_polls p ON p.account=a.seq
                 WHERE {POLLED} AND {SETTLED} ORDER BY a.seq"
            ))
            .map_err(failed)?;
        let rows = statement
            .query_map([], |row| {
                Ok(LimitReadRow {
                    account: unsigned(row.get(0)?),
                    read_ms: row.get::<_, Option<i64>>(1)?.map(unsigned),
                    tried_ms: row.get::<_, Option<i64>>(2)?.map(unsigned),
                    failed: row.get(3)?,
                    asked: row.get(4)?,
                    next_ms: unsigned(row.get(5)?),
                })
            })
            .map_err(failed)?;
        Ok(LimitReadRows {
            items: rows.collect::<Result<_, _>>().map_err(failed)?,
        })
    }

    #[cfg(not(unix))]
    fn ask_limits(&self, caller: &'static str) -> Result<(), Refusal> {
        Self::admit(caller)?;
        Err(rejected("usage_poll_unserved"))
    }

    #[cfg(unix)]
    fn ask_limits(&self, caller: &'static str) -> Result<(), Refusal> {
        Self::admit(caller)?;
        self.db
            .execute(
                &format!(
                    "INSERT INTO model_limit_reads(account, asked)
                     SELECT a.seq, 1 FROM model_accounts a WHERE {POLLED} AND {SETTLED}
                     ON CONFLICT(account) DO UPDATE SET asked=1
                     WHERE next_ms<=?1 OR next_ms>?1+?2"
                ),
                params![
                    signed(self.now_ms)?,
                    signed(2 * crate::limits::SLOWEST.as_millis() as u64)?
                ],
            )
            .map(|_| ())
            .map_err(failed)
    }

    fn resets(&self, caller: &'static str) -> Result<ResetRows, Refusal> {
        Self::admit(caller)?;
        Ok(ResetRows {
            items: super::spend_ledger::rows(self.db).map_err(failed)?,
        })
    }

    #[cfg(not(unix))]
    fn request_reset(&self, caller: &'static str, _: u64, _: String) -> Result<(), Refusal> {
        Self::admit(caller)?;
        Err(rejected("usage_spend_unserved"))
    }

    #[cfg(unix)]
    fn request_reset(
        &self,
        caller: &'static str,
        account: u64,
        how: String,
    ) -> Result<(), Refusal> {
        Self::admit(caller)?;
        crate::limits::spend::request(self.db, signed(account)?, &how, self.now_ms)
            .map_err(rejected)
    }

    fn set_reset(
        &self,
        caller: &'static str,
        account: u64,
        window: String,
        at_ms: Option<u64>,
    ) -> Result<bool, Refusal> {
        Self::admit(caller)?;
        let column = match window.as_str() {
            "five_hour" => "five_reset_override",
            "weekly" => "week_reset_override",
            _ => return Err(rejected("model_rows_reading")),
        };
        let sql = format!("UPDATE model_accounts AS a SET {column}=?2 WHERE seq=?1 AND {SETTLED}");
        let at = at_ms.map(signed).transpose()?;
        self.db
            .execute(&sql, params![signed(account)?, at])
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    fn set_plan(&self, caller: &'static str, plan: PlanRow) -> Result<bool, Refusal> {
        Self::admit(caller)?;
        self.store_plan(&plan)
    }
}

/// Sends one bounded GET for a model list to a server on this computer and reads the
/// reply. Only plain http to a loopback address and a path ending `/models` or
/// `/api/tags` is sent, with no key. Input: the address. Output: the status and body,
/// `model_probe_refused` for any other address, or `account_models_unavailable`.
fn probe(url: &str) -> Result<LocalReply, Refusal> {
    let refused = || rejected("model_probe_refused");
    let unavailable = || rejected("account_models_unavailable");
    let found = crazyagent_plugin_model_access::catalog::address(url).map_err(rejected)?;
    let rest = url.strip_prefix("http://").ok_or_else(refused)?;
    let (authority, path) = rest
        .find('/')
        .map(|at| rest.split_at(at))
        .ok_or_else(refused)?;
    if !found.loopback || !(path.ends_with("/models") || path.ends_with("/api/tags")) {
        return Err(refused());
    }
    let named = authority.replacen("localhost", "127.0.0.1", 1);
    let target: SocketAddr = named
        .parse()
        .or_else(|_| {
            named
                .trim_matches(['[', ']'])
                .parse::<IpAddr>()
                .map(|ip| SocketAddr::new(ip, 80))
        })
        .unwrap_or_else(|_| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
    if !target.ip().is_loopback() {
        return Err(refused());
    }
    let deadline = Instant::now() + PROBE_TIME;
    let left = || {
        deadline
            .checked_duration_since(Instant::now())
            .filter(|left| !left.is_zero())
            .ok_or_else(unavailable)
    };
    let mut stream = TcpStream::connect_timeout(&target, left()?).map_err(|_| unavailable())?;
    stream
        .set_write_timeout(Some(left()?))
        .map_err(|_| unavailable())?;
    let request =
        format!("GET {path} HTTP/1.0\r\nHost: {authority}\r\nAccept: application/json\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|_| unavailable())?;
    let mut reply = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        stream
            .set_read_timeout(Some(left()?))
            .map_err(|_| unavailable())?;
        match stream.read(&mut chunk).map_err(|_| unavailable())? {
            0 => break,
            read if reply.len() + read <= PROBE_BYTES => reply.extend_from_slice(&chunk[..read]),
            _ => return Err(unavailable()),
        }
    }
    let split = reply
        .windows(4)
        .position(|mark| mark == b"\r\n\r\n")
        .ok_or_else(unavailable)?;
    let status = std::str::from_utf8(&reply[..split])
        .ok()
        .and_then(|head| head.split(' ').nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(unavailable)?;
    Ok(LocalReply {
        status,
        body: reply.split_off(split + 4),
    })
}

/// The most pools and the most projects of one pool the store answers.
const POOLS_MAX: usize = 64;

/// The most settings rows one read answers.
const SETTINGS_MAX: i64 = 64;

impl ModelRows<'_> {
    /// One text column of the rows a query finds for a key. Inputs: the query and the
    /// key. Output: the values.
    fn column<T: rusqlite::types::FromSql>(&self, sql: &str, key: &str) -> Result<Vec<T>, Refusal> {
        let mut statement = self.db.prepare(sql).map_err(failed)?;
        statement
            .query_map([key], |row| row.get(0))
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<T>>>()
            .map_err(failed)
    }

    /// Every pool in id order with its ordered members and projects. Output: the pools.
    pub(super) fn pool_rows(&self) -> Result<Vec<PoolRow>, Refusal> {
        let mut statement = self
            .db
            .prepare("SELECT id, name, strategy, fallback FROM model_pools ORDER BY id LIMIT ?1")
            .map_err(failed)?;
        let mut pools = statement
            .query_map([POOLS_MAX as i64], |row| {
                Ok(PoolRow {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    strategy: row.get(2)?,
                    fallback_allowed: row.get(3)?,
                    members: Vec::new(),
                    projects: Vec::new(),
                })
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        for pool in &mut pools {
            let members: Vec<i64> = self.column(
                "SELECT account FROM model_pool_members WHERE pool=?1 ORDER BY position",
                &pool.id,
            )?;
            pool.members = members.into_iter().map(unsigned).collect();
            pool.projects = self.column(
                "SELECT project FROM model_pool_projects WHERE pool=?1 ORDER BY project",
                &pool.id,
            )?;
        }
        Ok(pools)
    }

    /// Creates a pool or replaces it whole, its members in the given order. A member that
    /// is no saved account is refused `account_not_found`, and one more pool than
    /// [`POOLS_MAX`] is refused `pool_limit`. Input: the pool. Output: nothing.
    pub(super) fn replace_pool(&self, pool: &PoolRow) -> Result<(), Refusal> {
        let others: i64 = self
            .db
            .query_row(
                "SELECT COUNT(*) FROM model_pools WHERE id<>?1",
                [&pool.id],
                |row| row.get(0),
            )
            .map_err(failed)?;
        if others >= POOLS_MAX as i64 {
            return Err(rejected("pool_limit"));
        }
        for member in &pool.members {
            self.db
                .query_row(
                    &format!("SELECT 1 FROM model_accounts a WHERE seq=?1 AND {SETTLED}"),
                    [signed(*member)?],
                    |_| Ok(()),
                )
                .optional()
                .map_err(failed)?
                .ok_or_else(|| rejected("account_not_found"))?;
        }
        self.drop_pool(&pool.id)?;
        self.db
            .execute(
                "INSERT INTO model_pools(id,name,strategy,fallback) VALUES (?1,?2,?3,?4)",
                params![pool.id, pool.name, pool.strategy, pool.fallback_allowed],
            )
            .map_err(failed)?;
        for (position, member) in pool.members.iter().enumerate() {
            self.db
                .execute(
                    "INSERT INTO model_pool_members(pool,position,account) VALUES (?1,?2,?3)",
                    params![pool.id, position as i64, signed(*member)?],
                )
                .map_err(failed)?;
        }
        for project in &pool.projects {
            self.db
                .execute(
                    "INSERT INTO model_pool_projects(pool,project) VALUES (?1,?2)",
                    params![pool.id, project],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Deletes a pool with its members and projects. Input: its id. Output: whether it
    /// was there.
    pub(super) fn drop_pool(&self, id: &str) -> Result<bool, Refusal> {
        for sql in [
            "DELETE FROM model_pool_members WHERE pool=?1",
            "DELETE FROM model_pool_projects WHERE pool=?1",
        ] {
            self.db.execute(sql, [id]).map_err(failed)?;
        }
        self.db
            .execute("DELETE FROM model_pools WHERE id=?1", [id])
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    /// The summed usage of each account and model from `since_ms` on, at most 64 rows.
    /// Inputs: one project or `None` for every project, and the start. Output: the rows
    /// and whether more exist.
    fn sums(&self, project: Option<&str>, since_ms: u64) -> Result<ModelSumRows, Refusal> {
        let mut statement = self
            .db
            .prepare(
                "SELECT account, model, SUM(input), SUM(output), SUM(cache_read),
                        SUM(cache_write), SUM(cost_nanos)
                 FROM model_usage WHERE hour_ms>=?1 AND (?2 IS NULL OR project=?2)
                 GROUP BY account, model ORDER BY account, model LIMIT 65",
            )
            .map_err(failed)?;
        let mut rows = statement
            .query_map(params![signed(since_ms)?, project], |row| {
                Ok(ModelSums {
                    account: unsigned(row.get(0)?),
                    model: row.get(1)?,
                    input: unsigned(row.get(2)?),
                    output: unsigned(row.get(3)?),
                    cache_read: unsigned(row.get(4)?),
                    cache_write: unsigned(row.get(5)?),
                    cost_nanos: unsigned(row.get(6)?),
                })
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)?;
        let more = rows.len() > 64;
        rows.truncate(64);
        Ok(ModelSumRows { rows, more })
    }

    /// Every stored setting in key order, at most [`SETTINGS_MAX`]. Output: them.
    pub(super) fn all_settings(&self) -> Result<Vec<Setting>, Refusal> {
        let mut statement = self
            .db
            .prepare("SELECT key, value FROM model_settings ORDER BY key LIMIT ?1")
            .map_err(failed)?;
        statement
            .query_map([SETTINGS_MAX], |row| {
                Ok(Setting {
                    key: row.get(0)?,
                    value: row.get(1)?,
                })
            })
            .map_err(failed)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(failed)
    }

    /// Stores a setting, or removes it for no value; a new key past [`SETTINGS_MAX`] is
    /// refused `model_settings_full`. Inputs: the key and the value. Output: nothing.
    pub(super) fn store_setting(&self, key: &str, value: Option<&str>) -> Result<(), Refusal> {
        let Some(value) = value else {
            return self
                .db
                .execute("DELETE FROM model_settings WHERE key=?1", [key])
                .map(drop)
                .map_err(failed);
        };
        let others: i64 = self
            .db
            .query_row(
                "SELECT COUNT(*) FROM model_settings WHERE key<>?1",
                [key],
                |row| row.get(0),
            )
            .map_err(failed)?;
        if others >= SETTINGS_MAX {
            return Err(rejected("model_settings_full"));
        }
        self.db
            .execute(
                "INSERT INTO model_settings(key,value) VALUES (?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [key, value],
            )
            .map(drop)
            .map_err(failed)
    }

    /// Stores one account's rank, reserve and pin. Input: the plan. Output: whether the
    /// account is there.
    pub(super) fn store_plan(&self, plan: &PlanRow) -> Result<bool, Refusal> {
        self.db
            .execute(
                &format!(
                    "UPDATE model_accounts AS a SET rank=?2, reserve_percent=?3, pin=?4
                     WHERE seq=?1 AND {SETTLED}"
                ),
                params![
                    signed(plan.account)?,
                    plan.rank,
                    plan.reserve_percent,
                    plan.pin
                ],
            )
            .map(|changed| changed == 1)
            .map_err(failed)
    }
}
