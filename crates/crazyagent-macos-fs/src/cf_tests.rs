use crate::cf;

/// A null reference, as a call returns for no error or no object, makes no owner and
/// releases nothing.
#[test]
fn a_null_reference_makes_no_owner() {
    assert!(cf::Owned::new(std::ptr::null()).is_none());
}

/// A null reference, as a no-copy create call returns when it cannot make the string,
/// makes no borrow and releases nothing.
#[test]
fn a_null_string_makes_no_borrow() {
    assert!(cf::Borrowed::new(std::ptr::null()).is_none());
}
