use super::{ENV_VALUE_MIN, OUTPUT_MAX, holds, redact, redact_edges};

#[test]
fn a_value_inside_the_text_is_held() {
    assert!(holds(b"s3cret", b"--token=s3cret --verbose"));
}

#[test]
fn a_value_at_the_text_end_is_held() {
    assert!(holds(b"s3cret", b"TOKEN=s3cret"));
    assert!(holds(b"s3cret", b"s3cret"));
}

#[test]
fn an_empty_value_is_never_held() {
    assert!(!holds(b"", b"any text at all"));
    assert!(!holds(b"", b""));
}

#[test]
fn a_value_longer_than_the_text_is_not_held() {
    assert!(!holds(b"s3cret-longer", b"s3cret"));
    assert!(!holds(b"x", b""));
}

#[test]
fn a_one_byte_difference_is_not_held() {
    assert!(!holds(b"s3cret", b"--token=s3creT"));
    assert!(!holds(b"s3cret", b"--token=3cret"));
}

#[test]
fn overlapping_values_are_redacted_longest_first() {
    let output = b"token=ghp_abc123def and ghp_abc alone";
    assert_eq!(
        redact(output, &[b"ghp_abc", b"ghp_abc123def"], &[]),
        b"token=[REDACTED] and [REDACTED] alone".to_vec()
    );
    assert_eq!(
        redact(output, &[b"ghp_abc123def", b"ghp_abc"], &[]),
        b"token=[REDACTED] and [REDACTED] alone".to_vec()
    );
    assert_eq!(redact(b"aaaa", &[b"aa"], &[]), b"[REDACTED]".to_vec());
    assert_eq!(
        redact(b"x abcdef y", &[b"abc", b"bcdef"], &[]),
        b"x [REDACTED] y".to_vec()
    );
}

#[test]
fn a_value_at_the_buffers_end_is_redacted() {
    assert_eq!(
        redact(b"TOKEN=s3cret", &[b"s3cret"], &[]),
        b"TOKEN=[REDACTED]".to_vec()
    );
    assert_eq!(redact(b"s3cret", &[b"s3cret"], &[]), b"[REDACTED]".to_vec());
    assert_eq!(
        redact(b"at the end: install-key-01", &[], &[b"install-key-01"]),
        b"at the end: [REDACTED]".to_vec()
    );
    assert_eq!(redact(b"s3cre", &[b"s3cret"], &[]), b"s3cre".to_vec());
}

#[test]
fn an_empty_value_is_ignored() {
    let output = b"nothing secret here";
    assert_eq!(redact(output, &[b""], &[b""]), output.to_vec());
    assert_eq!(
        redact(output, &[b"", b"secret"], &[]),
        b"nothing [REDACTED] here".to_vec()
    );
    assert_eq!(
        redact(b"", &[b"secret"], &[b"longer-env"]),
        Vec::<u8>::new()
    );
}

#[test]
fn a_seven_byte_env_value_is_kept() {
    let value = b"1234567";
    assert_eq!(value.len() + 1, ENV_VALUE_MIN);
    let output = b"pid 1234567 started";
    assert_eq!(redact(output, &[], &[value]), output.to_vec());
    assert_eq!(
        redact(output, &[value], &[]),
        b"pid [REDACTED] started".to_vec()
    );
    assert_eq!(
        redact(b"pid 12345678 started", &[], &[b"12345678"]),
        b"pid [REDACTED] started".to_vec()
    );
}

#[test]
fn output_at_its_bound_is_redacted() {
    let mut output = vec![b'x'; OUTPUT_MAX - 6];
    output.extend_from_slice(b"s3cret");
    let redacted = redact(&output, &[b"s3cret"], &[]);
    assert!(redacted.ends_with(b"x[REDACTED]"));
    assert_eq!(redacted.len(), OUTPUT_MAX - 6 + 10);
}

#[test]
fn only_a_cut_edge_redacts_the_part_of_a_value_it_left() {
    let output = b"value-1 mid TOKEN-abc";
    let env: &[&[u8]] = &[b"secret-value-1", b"TOKEN-abcdef"];
    assert_eq!(
        redact_edges(output, &[], env, false, false),
        output.to_vec()
    );
    assert_eq!(
        redact_edges(output, &[], env, true, true),
        b"[REDACTED] mid [REDACTED]".to_vec()
    );
    assert_eq!(redact(output, &[], env), output.to_vec());
}

#[test]
fn an_edge_part_and_a_whole_value_it_touches_become_one_marker() {
    let env: &[&[u8]] = &[b"/opt/tools/bin", b"/bin/python3"];
    assert_eq!(
        redact_edges(b"ols/bin/python3 ok", &[], env, true, false),
        b"[REDACTED] ok".to_vec()
    );
}

#[test]
fn a_short_environment_value_is_not_redacted_at_an_edge() {
    let short = "v".repeat(ENV_VALUE_MIN - 1);
    let output = String::from("vv end v");
    assert_eq!(
        redact_edges(output.as_bytes(), &[], &[short.as_bytes()], true, true),
        output.into_bytes()
    );
}

#[test]
fn an_output_inside_a_longer_value_cut_at_both_edges_is_covered_whole() {
    let env: &[&[u8]] = &[b"AAAAsecret-partBBBB"];
    let output = b"secret-part";
    assert_eq!(
        redact_edges(output, &[], env, true, true),
        b"[REDACTED]".to_vec()
    );
    assert_eq!(redact_edges(output, &[], env, true, false), output.to_vec());
}

#[test]
fn a_short_secret_part_is_marked_at_an_edge() {
    let secrets: &[&[u8]] = &[b"pw1234"];
    assert_eq!(
        redact_edges(b"1234 ok", secrets, &[], true, false),
        b"[REDACTED] ok".to_vec()
    );
}

/// The redaction as it was written with a compare at every byte position: the oracle the
/// faster search must match byte for byte. Inputs: as [`redact_edges`]. Output: the
/// redacted bytes.
fn windowed_redact_edges(
    output: &[u8],
    secrets: &[&[u8]],
    env: &[&[u8]],
    front: bool,
    back: bool,
) -> Vec<u8> {
    let values = secrets
        .iter()
        .filter(|value| !value.is_empty())
        .chain(env.iter().filter(|value| value.len() >= ENV_VALUE_MIN));
    let mut covered = vec![false; output.len()];
    let length = output.len();
    for value in values {
        if front && back && holds(output, value) {
            covered.fill(true);
        }
        let parts = (1..value.len().min(length + 1)).rev();
        if let Some(part) = parts
            .clone()
            .find(|&k| front && output[..k] == value[value.len() - k..])
        {
            covered[..part].fill(true);
        }
        if let Some(part) = parts
            .clone()
            .find(|&k| back && output[length - k..] == value[..k])
        {
            covered[length - part..].fill(true);
        }
        if value.len() > length {
            continue;
        }
        for (start, window) in output.windows(value.len()).enumerate() {
            if window == *value {
                covered[start..start + value.len()].fill(true);
            }
        }
    }
    let mut redacted = Vec::new();
    let mut index = 0;
    while index < length {
        if covered[index] {
            redacted.extend_from_slice(b"[REDACTED]");
            while index < length && covered[index] {
                index += 1;
            }
        } else {
            redacted.push(output[index]);
            index += 1;
        }
    }
    redacted
}

/// Asserts `redact_edges` returns the oracle's bytes at all four edge cuts. Inputs: the
/// output, the secrets and the environment values. Output: none; a difference fails the
/// row with its inputs.
fn same_as_windowed(output: &[u8], secrets: &[&[u8]], env: &[&[u8]]) {
    for (front, back) in [(false, false), (true, false), (false, true), (true, true)] {
        assert_eq!(
            redact_edges(output, secrets, env, front, back),
            windowed_redact_edges(output, secrets, env, front, back),
            "output {output:?} secrets {secrets:?} env {env:?} front {front} back {back}"
        );
    }
}

/// The next value of a fixed linear congruential sequence. Input: the state. Output: the
/// new state, also the value.
fn next(state: &mut u64) -> u64 {
    *state = state
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *state >> 33
}

/// Up to `max` bytes over `ab`, so values overlap, repeat and touch both edges often.
/// Inputs: the state and the most bytes. Output: the bytes.
fn ab_bytes(state: &mut u64, max: u64) -> Vec<u8> {
    let length = next(state) % (max + 1);
    (0..length)
        .map(|_| {
            if next(state).is_multiple_of(2) {
                b'a'
            } else {
                b'b'
            }
        })
        .collect()
}

/// One redaction call: the output, the secrets and the environment values.
type Case<'a> = (&'a [u8], &'a [&'a [u8]], &'a [&'a [u8]]);

#[test]
fn every_redaction_case_redacts_as_the_windowed_search() {
    let short = "v".repeat(ENV_VALUE_MIN - 1);
    let bound = [b"x".repeat(OUTPUT_MAX - 6), b"s3cret".to_vec()].concat();
    let cases: &[Case] = &[
        (
            b"token=ghp_abc123def and ghp_abc alone",
            &[b"ghp_abc", b"ghp_abc123def"],
            &[],
        ),
        (
            b"token=ghp_abc123def and ghp_abc alone",
            &[b"ghp_abc123def", b"ghp_abc"],
            &[],
        ),
        (b"aaaa", &[b"aa"], &[]),
        (b"x abcdef y", &[b"abc", b"bcdef"], &[]),
        (b"TOKEN=s3cret", &[b"s3cret"], &[]),
        (b"s3cret", &[b"s3cret"], &[]),
        (b"at the end: install-key-01", &[], &[b"install-key-01"]),
        (b"s3cre", &[b"s3cret"], &[]),
        (b"nothing secret here", &[b""], &[b""]),
        (b"nothing secret here", &[b"", b"secret"], &[]),
        (b"", &[b"secret"], &[b"longer-env"]),
        (b"pid 1234567 started", &[], &[b"1234567"]),
        (b"pid 1234567 started", &[b"1234567"], &[]),
        (b"pid 12345678 started", &[], &[b"12345678"]),
        (&bound, &[b"s3cret"], &[]),
        (
            b"value-1 mid TOKEN-abc",
            &[],
            &[b"secret-value-1", b"TOKEN-abcdef"],
        ),
        (
            b"ols/bin/python3 ok",
            &[],
            &[b"/opt/tools/bin", b"/bin/python3"],
        ),
        (b"vv end v", &[], &[short.as_bytes()]),
        (b"secret-part", &[], &[b"AAAAsecret-partBBBB"]),
        (b"1234 ok", &[b"pw1234"], &[]),
    ];
    for (output, secrets, env) in cases {
        same_as_windowed(output, secrets, env);
    }
}

#[test]
fn a_value_at_the_first_or_last_byte_redacts_as_the_windowed_search() {
    for (output, value) in [
        (&b"s3cret then text"[..], &b"s3cret"[..]),
        (b"text then s3cret", b"s3cret"),
        (b"s3cret", b"s3cret"),
        (b"s", b"s"),
        (b"aaab", b"aab"),
        (b"abababa", b"aba"),
        (b"ssss3cret", b"s3cret"),
        (b"s3cres3cret", b"s3cret"),
    ] {
        same_as_windowed(output, &[value], &[]);
        same_as_windowed(output, &[], &[b"s3cret-env"]);
    }
    let heavy = [b"a".repeat(4_095), b"b".to_vec()].concat();
    same_as_windowed(&heavy, &[b"ab"], &[]);
    same_as_windowed(&heavy, &[b"aab", b"ab"], &[b"aaaaaaab"]);
}

#[test]
fn an_installer_output_cut_anywhere_redacts_as_the_windowed_search() {
    let secrets: &[&[u8]] = &[
        b"ghp_owner-paste-0123456789abcdef0123",
        b"sk-other-secret-value-0123456789",
        b"third-secret-9876543210",
    ];
    let env: &[&[u8]] = &[b"/Users/perf/home", b"value-of-env-12345"];
    let mut output: Vec<u8> = (0..4_096).map(|at| b'a' + (at % 26) as u8).collect();
    for (at, value) in [
        (100, secrets[0]),
        (1_500, secrets[1]),
        (3_000, secrets[2]),
        (3_600, env[1]),
    ] {
        output[at..at + value.len()].copy_from_slice(value);
    }
    for (from, to) in [
        (0, 4_096),
        (110, 3_610),
        (1_520, 3_010),
        (105, 120),
        (100, 136),
        (3_605, 4_096),
    ] {
        same_as_windowed(&output[from..to], secrets, env);
    }
}

#[test]
fn overlapping_and_repeated_values_redact_as_the_windowed_search() {
    let mut state = 0x5eed_u64;
    for _ in 0..20_000 {
        let output = ab_bytes(&mut state, 24);
        let secrets: Vec<Vec<u8>> = (0..next(&mut state) % 4)
            .map(|_| ab_bytes(&mut state, 5))
            .collect();
        let env: Vec<Vec<u8>> = (0..next(&mut state) % 3)
            .map(|_| ab_bytes(&mut state, 12))
            .collect();
        let secrets: Vec<&[u8]> = secrets.iter().map(Vec::as_slice).collect();
        let env: Vec<&[u8]> = env.iter().map(Vec::as_slice).collect();
        same_as_windowed(&output, &secrets, &env);
    }
}
