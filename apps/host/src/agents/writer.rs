use std::sync::OnceLock;

use kernel_sandbox::policy::AgentAccess;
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

    /// Whether something a confined run started may still run. Input: this boot, none when it
    /// cannot be told.
    pub(crate) fn may_remain(&self, boot: Option<&str>) -> bool {
        [&self.running, &self.lost]
            .into_iter()
            .flatten()
            .any(|then| then.is_empty() || boot.is_none_or(|now| then == now))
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

#[cfg(target_os = "macos")]
fn read_boot() -> Option<String> {
    let read = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.bootsessionuuid"])
        .env_clear()
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8(read.stdout).ok()?.trim().to_owned();
    (read.status.success() && !text.is_empty()).then_some(text)
}

#[cfg(not(target_os = "macos"))]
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
        assert!(!Writer::default().may_remain(Some("a")));
        assert!(
            !Writer::default()
                .begun(FULL, Some("a"))
                .may_remain(Some("a"))
        );
    }
}
