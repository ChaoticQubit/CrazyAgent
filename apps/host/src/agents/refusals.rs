use kernel_processes::exec::{CLEANUP_UNCONFIRMED, End};
use sdk::Refusal;

/// The answer of a stop. Input: what is known of what was stopped. Output: Ok, or
/// `agents_stop_unconfirmed` when what should have confirmed all of it ended did not.
pub(super) fn stopped(end: End) -> Result<(), Refusal> {
    match end {
        End::Unconfirmed => Err(failed("agents_stop_unconfirmed")),
        _ => Ok(()),
    }
}

/// The refusal of a run that did not start. Input: the run table's code.
pub(super) fn unstarted(code: &str) -> Refusal {
    match code {
        CLEANUP_UNCONFIRMED => failed("agents_stop_unconfirmed"),
        code => failed(code),
    }
}

/// Logs why something the owner started did not start, by its fixed code alone. Inputs: what
/// was started and the refusal.
pub(super) fn start_refused(what: &'static str, refusal: &Refusal) {
    let code = match refusal {
        Refusal::Rejected { code } | Refusal::Failed { code } => code.as_str(),
        _ => "not_allowed",
    };
    eprintln!("agents_start_refused what={what} code={code}");
}

/// The refusal of a request that can never be served as asked. Input: its code.
pub(super) fn rejected(code: &str) -> Refusal {
    Refusal::Rejected {
        code: code.to_owned(),
    }
}

/// The refusal of a request that was tried and did not work. Input: its code.
pub(super) fn failed(code: &str) -> Refusal {
    Refusal::Failed {
        code: code.to_owned(),
    }
}
