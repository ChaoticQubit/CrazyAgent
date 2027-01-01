#[cfg(target_os = "linux")]
mod a11y;
#[cfg(all(test, target_os = "linux"))]
mod a11y_rows;
mod clip;
mod frame;
mod handed;
#[cfg(all(test, target_os = "linux"))]
mod host_rows;
mod ime;
#[cfg(all(test, target_os = "linux"))]
mod ime_rows;
mod keys;
mod line;
mod place;
#[cfg(all(test, target_os = "linux"))]
mod rows;
mod seat;
#[cfg(target_os = "linux")]
mod signals;
#[cfg(target_os = "linux")]
mod surface;
#[cfg(all(test, target_os = "linux"))]
mod surface_tests;
#[cfg(target_os = "linux")]
mod until;
#[cfg(target_os = "linux")]
mod view;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg(target_os = "linux")]
mod x11;

#[cfg(target_os = "linux")]
pub use a11y::Reader;
#[cfg(target_os = "linux")]
pub use clip::Clip;
#[cfg(target_os = "linux")]
pub use frame::Request;
#[cfg(target_os = "linux")]
pub use surface::on_screen;
#[cfg(target_os = "linux")]
pub use view::View;

/// Runs what a GTK handler does and keeps a panic out of GTK's own frames, where it would end
/// the app. Inputs: what the handler answers then and what it does. Output: its answer.
pub fn caught<T>(otherwise: T, call: impl FnOnce() -> T) -> T {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(call)).unwrap_or(otherwise)
}

#[cfg(test)]
mod tests {
    use super::caught;

    #[test]
    fn a_panic_in_a_handler_ends_in_the_answer_it_was_given() {
        assert_eq!(caught(1, || 2), 2);
        assert_eq!(caught(1, || panic!("a handler's bug")), 1);
    }
}
