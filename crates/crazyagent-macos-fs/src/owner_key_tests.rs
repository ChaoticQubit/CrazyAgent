use crate::owner_key::verify;

const ENROLLED: &str = "047227695ed107ff4c100fed67b7b91014afdb23f126dcf3c8e4a67a59997bbdf7b47cfb47a485d491b34f8ed040bc6bfd99374d8975b1a801cf2532dbbfab9871";
const OTHER: &str = "04aeee254ffc45170bb89d686eeacc60d2f5dcd56b560b64740bd8eb816601955eed32ab2a30b3dcb91c6206009709635d0323b4f868b98d29f1b5458ab332fd65";
const SIGNED_BY_ENROLLED: &str = "3046022100c8a92c16e5d5183bdb30fbeb5773091f41cc592d72ea258cd40efe4c77fde4a2022100958df78b4cb6af3cb55a0db5bc54095d83e8136849857b331245908f0f851f8b";
const SIGNED_BY_OTHER: &str = "304502210091b5a3edae9ba5f8188d584e4196d13f28302ba16842be9f5e82cf647c59122902204d52f6ac55e9258c6a8634007a47e926ad10ffdf9df6055bdb1955219b459e3a";

fn bytes(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

/// The message the client's key signs: the version and purpose, the engine's nonce, and
/// the owner's uid as 4 big-endian bytes. Inputs: the nonce byte and the uid. Output: the
/// bytes.
fn message(fill: u8, uid: u32) -> Vec<u8> {
    let mut message = b"crazyagent-advanced-v1".to_vec();
    message.extend_from_slice(&[fill; 32]);
    message.extend_from_slice(&uid.to_be_bytes());
    message
}

#[test]
fn a_signature_by_the_enrolled_key_verifies() {
    assert!(verify(
        &bytes(ENROLLED),
        &message(0x11, 501),
        &bytes(SIGNED_BY_ENROLLED)
    ));
}

#[test]
fn a_signature_by_another_key_is_refused() {
    assert!(verify(
        &bytes(OTHER),
        &message(0x11, 501),
        &bytes(SIGNED_BY_OTHER)
    ));
    assert!(!verify(
        &bytes(ENROLLED),
        &message(0x11, 501),
        &bytes(SIGNED_BY_OTHER)
    ));
}

#[test]
fn a_signature_over_another_nonce_is_refused() {
    assert!(!verify(
        &bytes(ENROLLED),
        &message(0x22, 501),
        &bytes(SIGNED_BY_ENROLLED)
    ));
    assert!(!verify(
        &bytes(ENROLLED),
        &message(0x11, 502),
        &bytes(SIGNED_BY_ENROLLED)
    ));
}

#[test]
fn a_malformed_key_or_signature_is_refused() {
    let message = message(0x11, 501);
    let signature = bytes(SIGNED_BY_ENROLLED);
    let key = bytes(ENROLLED);
    assert!(!verify(&key[..64], &message, &signature));
    assert!(!verify(&[], &message, &signature));
    assert!(!verify(&[0x04; 65], &message, &signature));
    assert!(!verify(&key, &message, &signature[..70]));
    assert!(!verify(&key, &message, &[]));
}
