use super::*;

#[test]
fn an_entry_of_an_unknown_type_may_be_as_short_as_its_header() {
    let short = vec![0x2a, 0, 4, 0];
    let list = acl(&[
        short.clone(),
        ace(ACCESS_ALLOWED, 0, MODIFY, &CONTAINER),
        short.clone(),
    ]);
    assert_eq!(entries(&list).unwrap().len(), 1);
    let rest = acl(&[short.clone(), short.clone()]);
    assert_eq!(without_any(&list, &CONTAINER), Ok(Some(rest)));
    assert!(other_writer(&list, &SYSTEM, MODIFY).is_err());
    assert!(entries(&acl(&[vec![0x2a, 0, 3]])).is_err());
    for read in [ACCESS_ALLOWED, ACCESS_DENIED, MANDATORY_LABEL] {
        assert!(spans(&acl(&[vec![read, 0, 4, 0]])).is_err(), "{read}");
    }
}

#[test]
fn malformed_lists_are_refused_not_read_past() {
    let good = acl(&[ace(ACCESS_ALLOWED, 0x03, MODIFY, &CONTAINER)]);
    assert!(entries(&good[..7]).is_err());
    let mut short = good.clone();
    short[2..4].copy_from_slice(&200u16.to_le_bytes());
    assert!(entries(&short).is_err());
    let mut count = good.clone();
    count[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert!(entries(&count).is_err());
    let mut ace_size = good.clone();
    ace_size[10..12].copy_from_slice(&4u16.to_le_bytes());
    assert!(entries(&ace_size).is_err());
    let mut sid_count = good.clone();
    sid_count[17] = 40;
    assert!(entries(&sid_count).is_err());
    let mut revision = good.clone();
    revision[16] = 2;
    assert!(entries(&revision).is_err());
    assert!(converge(&sid_count, &CONTAINER, Access::Modify, true).is_err());
    assert!(!reads(&revision, &CONTAINER));
    assert!(entries(&acl(&[])).unwrap().is_empty());
}
