use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use sdk::Refusal;
use sdk::generated::agents;
use sdk::generated::harness::{
    HarnessFound, HarnessPathChosen, HarnessRow, HarnessVersions, Serve, SignIn, SignInState,
};
use sdk::generated::programs::{self, Program};
use sdk::generated::storage;

use crate::spec::{self, Harness, PATH_BYTES_MAX};

/// The storage key prefix of the file the owner chose for a harness.
const PATH_KEY: &str = "path/";

/// What the served calls read and write through the bound host.
pub(crate) trait Shelf {
    fn find(&mut self, program: &str) -> Result<Vec<Program>, Refusal>;
    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal>;
    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal>;
    fn remove(&mut self, key: &str) -> Result<(), Refusal>;
    fn chosen_event(&mut self, id: &str) -> Result<(), Refusal>;
}

struct Bus<'a>(&'a dyn sdk::Host);

impl Shelf for Bus<'_> {
    fn find(&mut self, program: &str) -> Result<Vec<Program>, Refusal> {
        programs::find(self.0, String::from(program))
    }

    fn get(&mut self, key: &str) -> Result<Option<Vec<u8>>, Refusal> {
        storage::get(self.0, String::from(key))
    }

    fn put(&mut self, key: &str, value: Vec<u8>) -> Result<(), Refusal> {
        storage::put(self.0, String::from(key), value)
    }

    fn remove(&mut self, key: &str) -> Result<(), Refusal> {
        storage::remove(self.0, String::from(key)).map(|_| ())
    }

    fn chosen_event(&mut self, id: &str) -> Result<(), Refusal> {
        sdk::generated::harness::emit_harness_path_chosen(
            self.0,
            &HarnessPathChosen {
                id: String::from(id),
            },
        )
    }
}

fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: String::from(code),
    }
}

fn known(id: &str) -> Result<&'static Harness, Refusal> {
    spec::harness(id).map_err(failed)
}

struct State {
    candidates: Vec<String>,
    path: Option<String>,
    version: Option<String>,
    chosen: bool,
}

fn kept_of(harness: &Harness, found: &[Program]) -> Result<Vec<String>, Refusal> {
    let paths: Vec<&str> = found.iter().map(|one| one.path.as_str()).collect();
    Ok(spec::kept(harness, &paths, &[])
        .map_err(failed)?
        .into_iter()
        .map(String::from)
        .collect())
}

fn state(host: &mut dyn Shelf, harness: &Harness) -> Result<State, Refusal> {
    let program = harness.programs[0];
    let found = host.find(program)?;
    let candidates = kept_of(harness, &found)?;
    let stored = host
        .get(&format!("{PATH_KEY}{}", harness.id))?
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    let chosen = stored.is_some();
    let path = match stored {
        Some(saved) => candidates.iter().find(|one| **one == saved).cloned(),
        None => candidates.first().cloned(),
    };
    let version = path.as_ref().and_then(|path| {
        found
            .iter()
            .find(|one| one.path == *path)
            .and_then(|one| one.version.clone())
    });
    assert!(
        path.is_none() || !candidates.is_empty(),
        "a path is a candidate"
    );
    Ok(State {
        candidates,
        path,
        version,
        chosen,
    })
}

/// Every harness with the file that would run it. Input: the host. Output: one row per
/// harness in catalog order.
pub(crate) fn list(host: &mut dyn Shelf) -> Result<Vec<HarnessRow>, Refusal> {
    spec::catalog()
        .iter()
        .map(|harness| {
            let state = state(host, harness)?;
            Ok(HarnessRow {
                id: harness.id.to_string(),
                name: harness.name.to_string(),
                path: state.path,
                version: state.version,
                chosen: state.chosen,
            })
        })
        .collect()
}

/// The installed version of one harness. The latest release is not looked up, so `latest`
/// is always none. Inputs: the host and the id. Output: the versions, or `harness_unknown`.
pub(crate) fn versions(host: &mut dyn Shelf, id: &str) -> Result<HarnessVersions, Refusal> {
    let harness = known(id)?;
    let state = state(host, harness)?;
    Ok(HarnessVersions {
        id: harness.id.to_string(),
        installed: state.version,
        latest: None,
    })
}

/// Looks for one harness again. Inputs: the host and the id. Output: the candidates, the
/// file that would run it, none when the chosen one is gone, and whether one was chosen.
pub(crate) fn find(host: &mut dyn Shelf, id: &str) -> Result<HarnessFound, Refusal> {
    let harness = known(id)?;
    let state = state(host, harness)?;
    Ok(HarnessFound {
        id: harness.id.to_string(),
        candidates: state.candidates,
        path: state.path,
        chosen: state.chosen,
    })
}

/// Saves the file the owner chose for a harness, or with none clears the choice. A file is
/// taken only when this computer's own search returns it now. Inputs: the host, the id and
/// the path. Output: what a find answers afterwards, or `harness_unknown` or the path
/// check's code, which saves nothing.
pub(crate) fn choose(
    host: &mut dyn Shelf,
    id: &str,
    path: Option<String>,
) -> Result<HarnessFound, Refusal> {
    let harness = known(id)?;
    let key = format!("{PATH_KEY}{}", harness.id);
    match path {
        Some(path) => {
            if path.len() > PATH_BYTES_MAX {
                return Err(failed(spec::PATH_TOO_LONG));
            }
            let found = host.find(harness.programs[0])?;
            let kept = kept_of(harness, &found)?;
            let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
            spec::chosen(harness, &path, &kept).map_err(failed)?;
            host.put(&key, path.into_bytes())?;
        }
        None => host.remove(&key)?,
    }
    host.chosen_event(harness.id)?;
    find(host, id)
}

/// The harnesses plugin's server for the `harness` stem. It holds no state: the chosen
/// files live in the plugin's own storage.
pub struct Harnesses;

/// The served provider the host's generated `served()` names for the `harness` stem.
pub static HARNESS: Harnesses = Harnesses;

impl Serve for Harnesses {
    /// Lists every harness with the file that would run it. Inputs: the bound host and the
    /// caller. Output: the rows, or the refusal.
    fn list(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
    ) -> Result<Vec<HarnessRow>, Refusal> {
        list(&mut Bus(host))
    }

    /// Reads the installed version of a harness. Inputs: the bound host, the caller and the
    /// id. Output: the versions, or the refusal.
    fn versions(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        id: String,
    ) -> Result<HarnessVersions, Refusal> {
        versions(&mut Bus(host), &id)
    }

    /// Looks for a harness. Inputs: the bound host, the caller and the id. Output: what was
    /// found, or the refusal.
    fn find(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        id: String,
    ) -> Result<HarnessFound, Refusal> {
        find(&mut Bus(host), &id)
    }

    /// Saves or clears the chosen file of a harness and emits `HarnessPathChosen`. Inputs:
    /// the bound host, the caller, the id and the path. Output: what was found, or the
    /// refusal.
    fn choose_path(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        id: String,
        path: Option<String>,
    ) -> Result<HarnessFound, Refusal> {
        choose(&mut Bus(host), &id, path)
    }

    /// Starts an account's sign-in with its maker, after the owner confirms. Inputs: the
    /// bound host, the caller, the harness id, the account and whether to use a device code.
    /// Output: where the sign-in stands, or the refusal.
    fn sign_in(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        account: u64,
        device_code: bool,
    ) -> Result<SignIn, Refusal> {
        known(&harness)?;
        agents::sign_in(host, harness, account, device_code).map(shown)
    }

    /// Reads where an account's sign-in stands. Inputs: the bound host, the caller, the
    /// harness id and the account. Output: it, or the refusal.
    fn sign_in_status(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        account: u64,
    ) -> Result<SignIn, Refusal> {
        known(&harness)?;
        agents::sign_in_status(host, harness, account).map(shown)
    }

    /// Gives a waiting sign-in the code from the owner's browser. Inputs: the bound host,
    /// the caller, the harness id, the account and the code. Output: none, or the refusal.
    fn sign_in_code(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        account: u64,
        code: String,
    ) -> Result<(), Refusal> {
        known(&harness)?;
        agents::sign_in_code(host, harness, account, code)
    }

    /// Ends a sign-in that is waiting. Inputs: the bound host, the caller, the harness id
    /// and the account. Output: none, or the refusal.
    fn sign_in_cancel(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        account: u64,
    ) -> Result<(), Refusal> {
        known(&harness)?;
        agents::sign_in_cancel(host, harness, account)
    }

    /// Signs an account out, after the owner confirms. Inputs: the bound host, the caller,
    /// the harness id and the account. Output: none, or the refusal.
    fn sign_out(
        &self,
        host: &dyn sdk::Host,
        _caller: &'static str,
        harness: String,
        account: u64,
    ) -> Result<(), Refusal> {
        known(&harness)?;
        agents::sign_out(host, harness, account)
    }
}

fn shown(from: agents::SignIn) -> SignIn {
    SignIn {
        state: match from.state {
            agents::SignInState::SignedOut => SignInState::SignedOut,
            agents::SignInState::Starting => SignInState::Starting,
            agents::SignInState::Waiting => SignInState::Waiting,
            agents::SignInState::SignedIn => SignInState::SignedIn,
            agents::SignInState::Failed => SignInState::Failed,
        },
        url: from.url,
        code: from.code,
        wants_code: from.wants_code,
        error: from.error,
    }
}

#[cfg(test)]
mod tests;
