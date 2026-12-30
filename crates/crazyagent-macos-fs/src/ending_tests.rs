use super::{ExitReason, exit_reason, sender};
use std::os::unix::process::ExitStatusExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

/// Waits until a child that is not reaped has a reason for its end.
fn reason_of(child: &Child) -> ExitReason {
    let pid = i32::try_from(child.id()).expect("a pid");
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(reason) = exit_reason(pid) {
            return reason;
        }
        assert!(Instant::now() < until, "no reason was kept");
        std::thread::yield_now();
    }
}

#[test]
fn a_signalled_process_tells_who_sent_the_signal() {
    let mut child = Command::new("/bin/sleep").arg("30").spawn().expect("sleep");
    let pid = i32::try_from(child.id()).expect("a pid");
    assert_eq!(exit_reason(pid), None);
    let mut kill = Command::new("/bin/kill")
        .args(["-KILL", &pid.to_string()])
        .spawn()
        .expect("kill");
    let reason = reason_of(&child);
    assert_eq!(reason.to_string(), format!("sender=kill[{}]", kill.id()));
    assert!(kill.wait().expect("kill ended").success());
    assert_eq!(child.wait().expect("reaped").signal(), Some(9));
    assert_eq!(exit_reason(pid), None);
}

#[test]
fn a_reason_without_a_sender_names_the_system() {
    let reason = |space| ExitReason {
        space,
        code: 1,
        sender: None,
    };
    assert_eq!(reason(2).to_string(), "sender=unknown");
    assert_eq!(reason(9).to_string(), "by_system=9 reason=1");
}

#[test]
fn records_cut_or_of_another_shape_name_no_sender() {
    let record = |kind: u32, body: &[u8]| {
        let mut bytes = kind.to_le_bytes().to_vec();
        bytes.extend(u32::try_from(body.len()).expect("short").to_le_bytes());
        bytes.extend([0; 8]);
        bytes.extend(body);
        bytes.resize(bytes.len().next_multiple_of(16), 0);
        bytes
    };
    let whole = [
        record(1, &[7; 5]),
        record(0x36, &[9, 1, 0, 0]),
        record(0x37, b"a b\x1b\0rest"),
    ]
    .concat();
    let found = sender(&whole).expect("a sender");
    assert_eq!((found.pid, found.name.as_str()), (265, "a?b?"));
    for cut in 0..whole.len() - 16 {
        assert_eq!(sender(&whole[..cut]), None, "{cut}");
    }
    let mut endless = whole;
    endless[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(sender(&endless), None);
}
