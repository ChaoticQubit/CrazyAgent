use std::sync::OnceLock;
#[cfg(unix)]
use std::time::Duration;

use kernel_sandbox::policy::AgentAccess;
#[cfg(unix)]
use rustix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};

/// What could last write an agent's copy, saved before a run that can and after one that no
/// longer does, so a stop between the two leaves the narrower answer. The default, which a
/// record that does not say has, is a confined run that ended.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub(crate) struct Writer {
    /// The level of the last run that started, or that the copy was made ready for.
    level: AgentAccess,
    /// The boot of this computer a confined run began in, until all of it is known ended.
    #[serde(default)]
    running: Option<String>,
    /// The boot in which a confined run ended without it being known that all of it did.
    #[serde(default)]
    lost: Option<String>,
}

impl Writer {
    /// What can write a copy the host is about to make for a run at a level.
    pub(crate) fn of_new(level: AgentAccess) -> Self {
        Self {
            level,
            ..Self::default()
        }
    }

    /// Whether a run at a level has more reach than what last could write the copy, so that
    /// what it left must not act by itself.
    pub(crate) fn confined_before(&self, access: AgentAccess) -> bool {
        access == AgentAccess::Full && self.level != AgentAccess::Full
    }

    /// Whether something a confined run started may still run. Input: this boot, none when it
    /// cannot be told.
    pub(crate) fn may_remain(&self, boot: Option<&str>) -> bool {
        [&self.running, &self.lost]
            .into_iter()
            .flatten()
            .any(|then| then.is_empty() || boot.is_none_or(|now| then == now))
    }

    /// Whether a restart of the computer would show that nothing remains. Input: this boot,
    /// none when it cannot be told.
    pub(crate) fn restart_tells(&self, boot: Option<&str>) -> bool {
        let named = |then: &String| !then.is_empty();
        boot.is_some() && [&self.running, &self.lost].into_iter().flatten().all(named)
    }

    /// The same once a run at a level starts in a boot.
    pub(crate) fn begun(&self, access: AgentAccess, boot: Option<&str>) -> Self {
        let lost = self.may_remain(boot);
        let now = || Some(boot.unwrap_or_default().to_owned());
        Self {
            level: access,
            running: (access != AgentAccess::Full).then(now).flatten(),
            lost: lost.then(now).flatten(),
        }
    }

    /// The same once the run ended. Input: whether everything it started is known to have.
    pub(crate) fn ended(&self, confirmed: bool) -> Self {
        let lost = match confirmed {
            true => self.lost.clone(),
            false => self.running.clone().or_else(|| self.lost.clone()),
        };
        Self {
            level: self.level,
            running: None,
            lost,
        }
    }
}

/// What names the time since this computer started, which no process outlives. Output: it,
/// or none when it cannot be read.
pub(crate) fn boot() -> Option<&'static str> {
    static BOOT: OnceLock<Option<String>> = OnceLock::new();
    BOOT.get_or_init(read_boot).as_deref()
}

/// How long ago this computer started, the time it slept included.
#[cfg(unix)]
pub(crate) fn since_boot() -> Duration {
    #[cfg(target_os = "macos")]
    const SINCE_BOOT: ClockId = ClockId::Monotonic;
    #[cfg(not(target_os = "macos"))]
    const SINCE_BOOT: ClockId = ClockId::Boottime;
    let since = clock_gettime(SINCE_BOOT);
    Duration::from_secs(u64::try_from(since.tv_sec).unwrap_or(0))
}

#[cfg(windows)]
pub(crate) use crazyagent_win_sandbox::since_boot;

#[cfg(target_os = "macos")]
fn read_boot() -> Option<String> {
    use std::process::{Command, Stdio};
    let mut asked = Command::new("/usr/sbin/sysctl");
    asked.args(["-n", "kern.bootsessionuuid"]).env_clear();
    asked.stdin(Stdio::null()).stdout(Stdio::piped());
    asked.stderr(Stdio::null());
    let read = kernel_processes::spawn_gate::output(&mut asked).ok()?;
    let text = String::from_utf8(read.stdout).ok()?.trim().to_owned();
    (read.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(windows)]
fn read_boot() -> Option<String> {
    crazyagent_win_sandbox::boot_id()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn read_boot() -> Option<String> {
    let text = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: AgentAccess = AgentAccess::Full;
    const OWN: AgentAccess = AgentAccess::OwnBranch;

    #[test]
    fn only_full_access_after_a_confined_or_unknown_run_is_a_raise() {
        let unsaid: Writer = serde_json::from_str("{\"level\":\"sandboxed\"}").expect("reads");
        assert_eq!(unsaid, Writer::default());
        assert!(unsaid.confined_before(FULL));
        assert!(!unsaid.confined_before(OWN));
        let own = unsaid.begun(OWN, Some("a")).ended(true);
        assert!(own.confined_before(FULL));
        let full = own.begun(FULL, Some("a"));
        assert!(!full.confined_before(FULL));
        assert!(!full.ended(true).confined_before(FULL));
        assert!(full.begun(OWN, Some("a")).confined_before(FULL));
    }

    #[test]
    fn a_run_not_known_ended_may_remain_until_the_computer_starts_again() {
        let ran = Writer::default().begun(OWN, Some("a"));
        assert!(ran.may_remain(Some("a")), "a crash leaves it so");
        assert!(!ran.may_remain(Some("b")));
        assert!(ran.may_remain(None));
        assert!(!ran.ended(true).may_remain(Some("a")));
        assert!(!ran.ended(true).may_remain(None));
        let lost = ran.ended(false);
        assert!(lost.may_remain(Some("a")));
        let again = lost.begun(OWN, Some("a")).ended(true);
        assert!(again.may_remain(Some("a")), "a later run settles nothing");
        let after = lost.begun(OWN, Some("b")).ended(true);
        assert!(!after.may_remain(Some("b")));
        let crashed = ran.begun(OWN, Some("a")).ended(true);
        assert!(crashed.may_remain(Some("a")));
        let unnamed = Writer::default().begun(OWN, None);
        assert!(unnamed.may_remain(Some("a")));
        assert!(!unnamed.restart_tells(Some("a")));
        assert!(ran.restart_tells(Some("a")) && !ran.restart_tells(None));
        assert!(!Writer::default().may_remain(Some("a")));
        assert!(
            !Writer::default()
                .begun(FULL, Some("a"))
                .may_remain(Some("a"))
        );
    }
}
