#[cfg(test)]
use std::cell::RefCell;

#[cfg(test)]
type Act = Box<dyn FnMut(&str)>;

#[cfg(test)]
thread_local! {
    static ACT: RefCell<Option<Act>> = const { RefCell::new(None) };
}

/// Has every point a landing passes on this thread told to `act` while `run` runs.
#[cfg(test)]
pub(crate) fn acting<T>(act: impl FnMut(&str) + 'static, run: impl FnOnce() -> T) -> T {
    ACT.set(Some(Box::new(act)));
    let done = run();
    ACT.take();
    done
}

/// Names a point a landing passes. Input: the point.
#[cfg(test)]
pub(crate) fn at(point: &str) {
    let act = ACT.take();
    if let Some(mut act) = act {
        act(point);
        ACT.set(Some(act));
    }
}

/// Names a point a landing passes. Input: the point.
#[cfg(not(test))]
pub(crate) fn at(_: &str) {}
