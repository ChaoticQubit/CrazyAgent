const TRIES: u32 = 3;

/// Changes something that others change too and that cannot be locked: reads it, works out the new
/// state, reads it once more directly before the write and starts again when it is no longer the
/// same, at most three times. Inputs: the read; the edit, which gives the new state or none for no
/// change; and the write, which says whether the new state is there after it. Output: whether
/// anything was written, none when it kept changing, or the first error.
pub fn edited<S: PartialEq, W, E>(
    read: impl Fn() -> Result<S, E>,
    edit: impl Fn(&S) -> Result<Option<W>, E>,
    write: impl Fn(&S, &W) -> Result<bool, E>,
) -> Result<Option<bool>, E> {
    let mut written = false;
    for _ in 0..TRIES {
        let before = read()?;
        let Some(wanted) = edit(&before)? else {
            return Ok(Some(written));
        };
        if read()? != before {
            continue;
        }
        written = true;
        if write(&before, &wanted)? {
            return Ok(Some(true));
        }
    }
    Ok(None)
}

/// Puts something where nothing is, beside others that may do the same: looks, writes and looks again,
/// at most three times. Inputs: whether something is there, and the write, which says whether what is
/// there after it is what was written. Output: whether that is so, no when what is there is another's,
/// also one that came right after the write, or the first error.
pub fn placed<E>(
    there: impl Fn() -> Result<bool, E>,
    write: impl Fn() -> Result<bool, E>,
) -> Result<bool, E> {
    for _ in 0..TRIES {
        if there()? {
            return Ok(false);
        }
        if write()? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How often something is made to follow what others keep changing.
const FOLLOWS_MAX: u32 = 16;

/// Makes one thing follow another one that others change too: looks at that one, writes what follows from it
/// and looks again, until the look after the write is the one before it, sixteen times at most. So of two that
/// change the two things in this order, each either sees the other's change or has its own seen. Inputs: the
/// look and the write. Output: what the last write gave, none when the other one kept changing, or the first
/// error.
pub fn following<S: PartialEq, T, E>(
    mut look: impl FnMut() -> Result<S, E>,
    mut write: impl FnMut() -> Result<T, E>,
) -> Result<Option<T>, E> {
    let mut before = look()?;
    for _ in 0..FOLLOWS_MAX {
        let written = write()?;
        let after = look()?;
        if after == before {
            return Ok(Some(written));
        }
        before = after;
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const OURS: &str = "ours";

    /// Adds [`OURS`] to a list that another program extends while it is edited. Inputs: how often
    /// that happens before a write and how often right after one. Output: the result, the list at
    /// the end and the writes made.
    fn raced(before_write: u32, after_write: u32) -> (Option<bool>, Vec<String>, u32) {
        let list = RefCell::new(vec!["first".to_owned()]);
        let (early, late, writes) = (
            Cell::new(before_write),
            Cell::new(after_write),
            Cell::new(0),
        );
        let others = |left: &Cell<u32>| {
            let races = left.get() > 0;
            if races {
                left.set(left.get() - 1);
                let count = list.borrow().len();
                list.borrow_mut().push(format!("other {count}"));
            }
            races
        };
        let done = edited(
            || Ok::<_, ()>(list.borrow().clone()),
            |found| {
                others(&early);
                let there = found.iter().any(|entry| entry == OURS);
                Ok((!there).then(|| [found.clone(), vec![OURS.to_owned()]].concat()))
            },
            |_, wanted| {
                writes.set(writes.get() + 1);
                *list.borrow_mut() = wanted.clone();
                Ok(!others(&late))
            },
        );
        (done.unwrap(), list.into_inner(), writes.get())
    }

    #[test]
    fn a_change_made_between_the_read_and_the_write_is_kept() {
        let (done, list, writes) = raced(1, 0);
        assert_eq!(list, ["first", "other 1", OURS]);
        assert_eq!((done, writes), (Some(true), 1));
    }

    #[test]
    fn a_change_made_right_after_the_write_is_looked_at_again() {
        let (done, list, writes) = raced(0, 1);
        assert_eq!(list, ["first", OURS, "other 2"]);
        assert_eq!((done, writes), (Some(true), 1));
    }

    #[test]
    fn a_list_that_keeps_changing_is_left_as_it_is() {
        let (done, list, writes) = raced(u32::MAX, 0);
        assert_eq!((done, writes), (None, 0));
        assert_eq!(list, ["first", "other 1", "other 2", "other 3"]);
    }

    #[test]
    fn a_list_that_needs_nothing_is_not_written() {
        let done = edited(|| Ok::<_, ()>(1), |_| Ok(None::<u8>), |_, _| unreachable!());
        assert_eq!(done, Ok(Some(false)));
    }

    /// Another program puts its own thing there, or takes ours away, right after some of the writes.
    #[test]
    fn what_another_program_puts_there_after_the_write_is_not_taken_for_ours() {
        let raced = |after: &[Option<&'static str>]| {
            let (held, writes) = (Cell::new(None), Cell::new(0));
            let done = placed(
                || Ok::<_, ()>(held.get().is_some()),
                || {
                    let after = after.get(writes.get()).copied().unwrap_or(Some(OURS));
                    writes.set(writes.get() + 1);
                    held.set(after);
                    Ok(held.get() == Some(OURS))
                },
            );
            (done.unwrap(), held.get(), writes.get())
        };
        assert_eq!(raced(&[]), (true, Some(OURS), 1));
        assert_eq!(raced(&[Some("theirs")]), (false, Some("theirs"), 1));
        assert_eq!(raced(&[None]), (true, Some(OURS), 2));
        assert_eq!(raced(&[None; 3]), (false, None, 3));
    }

    /// One start hands the folder's list on to a file while another one takes an entry off the folder and off
    /// the file, at any moment of it: the file never keeps the entry.
    #[test]
    fn a_file_that_follows_its_folder_keeps_nothing_the_folder_lost_meanwhile() {
        for moment in 0..6 {
            let (folder, file) = (Cell::new(1), Cell::new(0));
            let steps = Cell::new(0);
            let others = || {
                if steps.get() == moment {
                    folder.set(0);
                    file.set(0);
                }
                steps.set(steps.get() + 1);
            };
            let done = following(
                || {
                    others();
                    Ok::<_, ()>(folder.get())
                },
                || {
                    others();
                    let passed = folder.get();
                    others();
                    file.set(passed);
                    Ok(())
                },
            );
            let kept = if moment < steps.get() { 0 } else { 1 };
            assert_eq!((done, file.get()), (Ok(Some(())), kept), "{moment}");
        }
        let looks = Cell::new(0);
        let changing = || {
            looks.set(looks.get() + 1);
            Ok::<_, ()>(looks.get())
        };
        assert_eq!(following(changing, || Ok(())), Ok(None));
        assert_eq!(looks.get(), FOLLOWS_MAX + 1);
    }
}
