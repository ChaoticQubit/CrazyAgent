/// Answers a request with no bytes, so a client reads a clean close and the host fixes no
/// reply shape before the session wire exists. Input: the request frame, its big-endian
/// length first, which the reader already bounded. Output: the empty reply.
pub(crate) async fn unserved(frame: Vec<u8>) -> Vec<u8> {
    assert!(
        frame.len() > 4,
        "a served frame carries a body after its length"
    );
    Vec::new()
}
