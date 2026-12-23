use super::{ModelRows, failed, rejected, signed, unsigned};
use rusqlite::{OptionalExtension, params};
use sdk::Refusal;
use sdk::generated::model_store::{self, LocalReply, NewAccount, StoredAccount};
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
                "SELECT seq, provider, method, name, url, model, keyed, signed_in
                 FROM model_accounts WHERE seq=?1",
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
                "UPDATE model_accounts SET name=?2 WHERE seq=?1",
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
            .execute("DELETE FROM model_accounts WHERE seq=?1", [account])
            .map(|changed| changed == 1)
            .map_err(failed)
    }

    fn probe_local(&self, caller: &'static str, url: String) -> Result<LocalReply, Refusal> {
        Self::admit(caller)?;
        probe(&url)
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
