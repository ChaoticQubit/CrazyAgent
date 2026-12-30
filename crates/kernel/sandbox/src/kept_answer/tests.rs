use super::*;
use std::cell::Cell;
use std::fs;

#[test]
fn a_good_answer_is_asked_once_and_a_missing_one_each_time() {
    let kept = KeptAnswer::none();
    let asked = Cell::new(0);
    let probe = |found: Option<u8>| {
        asked.set(asked.get() + 1);
        found
    };
    assert_eq!(kept.answer("here", || probe(None)), None);
    assert_eq!(kept.answer("here", || probe(None)), None);
    assert_eq!(asked.get(), 2);
    assert_eq!(kept.answer("here", || probe(Some(7))), Some(7));
    for _ in 0..3 {
        assert_eq!(kept.answer("here", || probe(None)), Some(7));
    }
    assert_eq!(asked.get(), 3);
}

/// An answer for something else is not given, and is gone once something else was asked.
#[test]
fn an_answer_is_dropped_when_what_it_depends_on_changes() {
    let kept = KeptAnswer::none();
    assert_eq!(kept.answer("old", || Some(1)), Some(1));
    assert_eq!(kept.answer("new", || None), None);
    assert_eq!(kept.answer("old", || None), None);
    assert_eq!(kept.answer("new", || Some(2)), Some(2));
    assert_eq!(kept.answer("new", || None), Some(2));
}

#[test]
fn a_probe_that_fails_after_another_held_gives_that_answer_and_holds_no_lock() {
    let kept = KeptAnswer::none();
    let late = kept.answer("here", || {
        assert_eq!(kept.answer("here", || Some(3)), Some(3));
        None
    });
    assert_eq!(late, Some(3));
    assert_eq!(kept.answer("here", || None), Some(3));
}

#[test]
fn a_file_that_is_replaced_or_rewritten_or_gone_has_another_mark() {
    let temp = tempfile::tempdir().unwrap();
    let helper = temp.path().join("helper");
    fs::write(&helper, "one").unwrap();
    let first = FileMark::read(&helper).expect("a mark");
    assert_eq!(FileMark::read(&helper), Some(first.clone()));
    fs::write(&helper, "other").unwrap();
    let rewritten = FileMark::read(&helper).expect("a mark");
    assert_ne!(rewritten, first);
    let next = temp.path().join("next");
    fs::write(&next, "other").unwrap();
    fs::rename(&next, &helper).unwrap();
    assert_ne!(FileMark::read(&helper), Some(rewritten));
    fs::remove_file(&helper).unwrap();
    assert_eq!(FileMark::read(&helper), None);
}
