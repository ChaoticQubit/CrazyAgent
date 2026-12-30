use super::group_footprint;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

const EACH: u64 = 48 << 20;

/// Two processes that each hold [`EACH`], say so and wait for a word to end.
const HOLD: &str = "my $child = fork; my $held = 'x' x (48 << 20); syswrite(STDOUT, 'y'); sysread(STDIN, my $end, 1); waitpid($child, 0) if $child;";

#[test]
fn a_groups_memory_is_what_all_of_its_processes_hold() {
    let mut leader = Command::new("/usr/bin/perl")
        .args(["-e", HOLD])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("perl");
    let mut ready = [0; 2];
    let mut out = leader.stdout.take().expect("its output");
    out.read_exact(&mut ready).expect("both hold their memory");
    let group = i32::try_from(leader.id()).expect("a pid");
    let held = group_footprint(group).expect("a footprint");
    assert!(held >= 2 * EACH, "{held}");
    let mut input = leader.stdin.take().expect("its input");
    input.write_all(b"ee").expect("the words");
    leader.wait().expect("ended");
    assert_eq!(group_footprint(group), None);
}
