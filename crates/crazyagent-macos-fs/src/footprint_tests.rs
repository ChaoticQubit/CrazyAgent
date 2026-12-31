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
    let held = group_footprint(group).expect("read").expect("a footprint");
    assert!(held >= 2 * EACH, "{held}");
    let mut input = leader.stdin.take().expect("its input");
    input.write_all(b"ee").expect("the words");
    leader.wait().expect("ended");
    assert_eq!(group_footprint(group).expect("read"), None);
}

/// Runs a perl program as the leader of its own group and gives the group's footprint once the
/// program has said it is ready, then ends it. Input: the program, which prints one byte when
/// ready and ends its children on a word. Output: what was read.
fn of_the_group(program: &str) -> std::io::Result<Option<u64>> {
    let mut leader = Command::new("/usr/bin/perl")
        .args(["-e", program])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("perl");
    let mut ready = [0; 1];
    let mut out = leader.stdout.take().expect("its output");
    out.read_exact(&mut ready).expect("it is ready");
    let held = group_footprint(i32::try_from(leader.id()).expect("a pid"));
    let mut input = leader.stdin.take().expect("its input");
    input.write_all(b"e").expect("the word");
    leader.wait().expect("ended");
    held
}

#[test]
fn a_group_of_many_processes_is_counted_whole() {
    let held = of_the_group(
        "my @all; for (1..300) { my $c = fork // die; if (!$c) { exec '/bin/sleep', '60' } push @all, $c } \
         my $big = 'x' x (768 << 20); syswrite(STDOUT, 'y'); sysread(STDIN, my $end, 1); kill 9, @all; 1 while wait > 0;",
    );
    let held = held.expect("read");
    assert!(held.is_some_and(|held| held >= 768 << 20), "{held:?}");
}

#[test]
fn a_process_that_cannot_be_read_is_an_error_and_no_empty_group() {
    let held = of_the_group(
        "my $c = fork // die; if (!$c) { exec '/usr/bin/top', '-l', '0', '-s', '1', '-stats', 'pid' } \
         select(undef, undef, undef, 0.5); syswrite(STDOUT, 'y'); sysread(STDIN, my $end, 1); kill 9, $c; waitpid $c, 0;",
    );
    let refused = held.expect_err("one process is not ours to read");
    assert_eq!(refused.raw_os_error(), Some(libc::EPERM));
}

#[test]
fn a_process_between_two_groups_is_read_as_its_own() {
    let mut child = Command::new("/bin/sleep").arg("60").spawn().expect("sleep");
    let held = group_footprint(i32::try_from(child.id()).expect("a pid")).expect("read");
    child.kill().expect("ended");
    child.wait().expect("reaped");
    assert!(held.is_some_and(|held| held > 0), "{held:?}");
}
