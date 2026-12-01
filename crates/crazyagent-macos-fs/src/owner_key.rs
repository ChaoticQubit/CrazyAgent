use crate::cf::{self, CfRef};

/// The length of an uncompressed P-256 public key in X9.63 form: 0x04, then X and Y.
pub const PUBLIC_KEY_BYTES: usize = 65;

/// The longest DER ECDSA P-256 signature.
pub const SIGNATURE_BYTES_MAX: usize = 72;

#[link(name = "Security", kind = "framework")]
#[allow(unsafe_code)]
unsafe extern "C" {
    static kSecAttrKeyType: CfRef;
    static kSecAttrKeyTypeECSECPrimeRandom: CfRef;
    static kSecAttrKeyClass: CfRef;
    static kSecAttrKeyClassPublic: CfRef;
    static kSecAttrKeySizeInBits: CfRef;
    static kSecKeyAlgorithmECDSASignatureMessageX962SHA256: CfRef;
    fn SecKeyCreateWithData(data: CfRef, attributes: CfRef, error: *mut CfRef) -> CfRef;
    fn SecKeyVerifySignature(
        key: CfRef,
        algorithm: CfRef,
        signed: CfRef,
        signature: CfRef,
        error: *mut CfRef,
    ) -> u8;
}

/// Whether a DER ECDSA signature over the message was made by the P-256 key whose public
/// half is given, checked by Security.framework with an in-memory public key: no keychain
/// item is read or made. A key or signature of the wrong shape fails before any system call.
/// Safety contract of its unsafe calls: the attribute statics are the system's constants;
/// every object passed is a live one this function owns until its end; the error out
/// pointers are null, so nothing is returned to release. Inputs: the X9.63 public key, the
/// message and the signature. Output: the answer.
#[allow(unsafe_code)]
pub fn verify(public_x963: &[u8], message: &[u8], signature: &[u8]) -> bool {
    if public_x963.len() != PUBLIC_KEY_BYTES
        || public_x963[0] != 0x04
        || signature.is_empty()
        || signature.len() > SIGNATURE_BYTES_MAX
    {
        return false;
    }
    let (Some(key_data), Some(signed), Some(signed_by), Some(bits)) = (
        cf::data(public_x963),
        cf::data(message),
        cf::data(signature),
        cf::number(256),
    ) else {
        return false;
    };
    let attributes = unsafe {
        cf::dictionary(&[
            (kSecAttrKeyType, kSecAttrKeyTypeECSECPrimeRandom),
            (kSecAttrKeyClass, kSecAttrKeyClassPublic),
            (kSecAttrKeySizeInBits, bits.get()),
        ])
    };
    let Some(attributes) = attributes else {
        return false;
    };
    let key = cf::Owned::new(unsafe {
        SecKeyCreateWithData(key_data.get(), attributes.get(), std::ptr::null_mut())
    });
    let Some(key) = key else {
        return false;
    };
    let verified = unsafe {
        SecKeyVerifySignature(
            key.get(),
            kSecKeyAlgorithmECDSASignatureMessageX962SHA256,
            signed.get(),
            signed_by.get(),
            std::ptr::null_mut(),
        )
    };
    verified != 0
}
