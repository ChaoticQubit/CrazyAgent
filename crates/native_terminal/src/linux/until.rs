use std::ffi::c_int;

use gtk::glib::translate::FromGlib;
use gtk::glib::{SourceId, ffi};

use super::caught;

/// A condition and the work that waits for it.
struct Held {
    holds: Box<dyn Fn() -> bool>,
    work: Box<dyn FnOnce()>,
}

/// A source of GLib's main loop: GLib's own part comes first, as GLib reads only that, and what
/// waits is none once it ran.
#[repr(C)]
struct Waiting {
    source: ffi::GSource,
    held: Option<Held>,
}

/// What GLib asks of a source: whether it is ready before the loop sleeps and after it woke, then
/// to run it, and to free it once nothing names it any more.
static ASKED: ffi::GSourceFuncs = ffi::GSourceFuncs {
    prepare: Some(prepare),
    check: Some(check),
    dispatch: Some(dispatch),
    finalize: Some(finalize),
    closure_callback: None,
    closure_marshal: None,
};

unsafe extern "C" fn prepare(source: *mut ffi::GSource, timeout: *mut c_int) -> ffi::gboolean {
    // SAFETY: GLib gives a place for the time the loop may sleep, which this leaves to others.
    unsafe { timeout.write(-1) };
    // SAFETY: GLib calls this for a source of `once`, as for `check`.
    unsafe { check(source) }
}

unsafe extern "C" fn check(source: *mut ffi::GSource) -> ffi::gboolean {
    // SAFETY: only `once` makes sources with these functions, so this is a whole `Waiting`, which
    // GLib keeps until `finalize`. A condition runs no loop, so nothing else names it meanwhile.
    let held = unsafe { &(*source.cast::<Waiting>()).held };
    let holds = || held.as_ref().is_some_and(|held| (held.holds)());
    ffi::gboolean::from(caught(false, holds))
}

unsafe extern "C" fn dispatch(
    source: *mut ffi::GSource,
    _: ffi::GSourceFunc,
    _: ffi::gpointer,
) -> ffi::gboolean {
    // SAFETY: as for `check`. What waits is taken out before it runs, so nothing of the source is
    // borrowed while it does.
    let held = unsafe { (*source.cast::<Waiting>()).held.take() };
    if let Some(held) = held {
        caught((), held.work);
    }
    ffi::G_SOURCE_REMOVE
}

unsafe extern "C" fn finalize(source: *mut ffi::GSource) {
    // SAFETY: GLib calls this once, after every other call, and frees the memory itself.
    let held = unsafe { (*source.cast::<Waiting>()).held.take() };
    caught((), || drop(held));
}

/// Runs work once a condition holds. GTK's loop asks for the condition on each of its turns, and
/// never wakes for it, so it has to be one that an event of GTK's own changes. Inputs: the
/// condition, which must run no loop, and the work. Output: what takes them away before they ran.
pub fn once(holds: impl Fn() -> bool + 'static, work: impl FnOnce() + 'static) -> SourceId {
    let held = Some(Held {
        holds: Box::new(holds),
        work: Box::new(work),
    });
    let size = u32::try_from(size_of::<Waiting>()).expect("a small source");
    // SAFETY: GLib reads the functions and changes none, and gives `size` zeroed bytes aligned for
    // any type, of which it fills its own part. The other part is written before the loop has
    // the source, which then holds the only reference left.
    unsafe {
        let source = ffi::g_source_new((&raw const ASKED).cast_mut(), size);
        (&raw mut (*source.cast::<Waiting>()).held).write(held);
        let id = ffi::g_source_attach(source, std::ptr::null_mut());
        ffi::g_source_unref(source);
        SourceId::from_glib(id)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    use gtk::glib::{self, ControlFlow, MainContext};

    use super::once;

    /// A condition a row changes, what counts the runs of its work, and both held by a source.
    fn waiting() -> (Rc<Cell<bool>>, Rc<Cell<u32>>, glib::SourceId) {
        let (holds, runs) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(0)));
        let (asked, ran) = (Rc::clone(&holds), Rc::clone(&runs));
        let source = once(move || asked.get(), move || ran.set(ran.get() + 1));
        (holds, runs, source)
    }

    #[test]
    fn work_runs_once_on_the_turn_its_condition_holds() {
        let turn = |sleeps| MainContext::default().iteration(sleeps);
        let (holds, runs, _) = waiting();
        for _ in 0..10 {
            assert!(!turn(false), "nothing is ready");
        }
        assert_eq!(runs.get(), 0);
        let changed = Rc::clone(&holds);
        glib::timeout_add_local_once(Duration::from_millis(5), move || changed.set(true));
        let late = glib::timeout_add_local(Duration::from_secs(10), || ControlFlow::Continue);
        assert!(turn(true), "the change wakes the loop");
        assert!(turn(true) && runs.get() == 1, "the loop does not sleep on");
        assert!(!turn(false) && runs.get() == 1, "it runs once");
        assert_eq!(Rc::strong_count(&holds), 1, "what waited is freed");
        late.remove();
    }

    #[test]
    fn work_taken_away_never_runs_and_a_panic_stays_out_of_the_loop() {
        let turn = || MainContext::default().iteration(false);
        let (holds, runs, source) = waiting();
        source.remove();
        holds.set(true);
        assert!(!turn() && runs.get() == 0);
        assert_eq!((Rc::strong_count(&holds), Rc::strong_count(&runs)), (1, 1));
        once(|| panic!("a condition's bug"), || ());
        once(|| true, || panic!("a bug of the work"));
        assert!(turn() && !turn(), "only the second was ready");
    }
}
