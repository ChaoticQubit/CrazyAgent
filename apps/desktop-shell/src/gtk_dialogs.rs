//! The questions the shell asks outside its page on Linux, in dialogs of the library that draws
//! its window, so no other program has to be installed for them.

use std::sync::mpsc;

use gtk::glib;
use gtk::prelude::*;
use host_client::picker::{DIALOG_WAIT, FAILED, Title};

/// The app's window on screen, which a dialog stands over and holds back; none before it opened.
fn window() -> Option<gtk::Window> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter(|widget| widget.is_visible())
        .find_map(|widget| widget.downcast().ok())
}

/// Runs work that waits for the owner on GTK's loop, and waits for it here. It is called on any
/// other thread. Input: what makes the work. Output: its answer, or none when the loop is gone.
fn on_loop<T: Send + 'static, W: Future<Output = T> + 'static>(
    work: impl FnOnce() -> W + Send + 'static,
) -> Option<T> {
    assert!(!gtk::is_initialized_main_thread(), "GTK's loop never waits");
    let (sender, receiver) = mpsc::channel();
    glib::idle_add_once(move || {
        glib::MainContext::default().spawn_local(async move {
            let _ = sender.send(work().await);
        });
    });
    receiver.recv().ok()
}

/// Shows the system's folder dialog over the app's window and waits for the owner. Input: what
/// the folder is for. Output: the picked path, or none when the owner cancelled or the dialog was
/// left open too long.
///
/// # Errors
///
/// `folder_dialog_failed` for a folder whose path is no text, or when the app is closing.
pub fn folder(title: Title) -> Result<Option<String>, &'static str> {
    on_loop(move || pick(title)).unwrap_or(Err(FAILED))
}

/// The folder dialog itself, on GTK's loop. Input and output: as [`folder`].
async fn pick(title: Title) -> Result<Option<String>, &'static str> {
    let dialog = gtk::FileChooserNative::new(
        Some(title.words()),
        window().as_ref(),
        gtk::FileChooserAction::SelectFolder,
        Some("Choose"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    let answer = tokio::select! {
        answer = dialog.run_future() => answer,
        () = glib::timeout_future(DIALOG_WAIT) => gtk::ResponseType::Cancel,
    };
    let picked = dialog.filename();
    dialog.destroy();
    if answer != gtk::ResponseType::Accept {
        return Ok(None);
    }
    let path = picked.and_then(|path| path.into_os_string().into_string().ok());
    path.map(Some).ok_or(FAILED)
}

/// Shows a question with two buttons over the app's window, or alone before that opened, and
/// waits for the owner. It may be called on any thread. Inputs: the title, the question and the
/// two buttons. Output: true only for `yes`.
pub fn question(title: &str, text: &str, no: &str, yes: &str) -> bool {
    let [title, text, no, yes] = [title, text, no, yes].map(str::to_owned);
    let made = move || {
        let dialog = gtk::MessageDialog::new(
            window().as_ref(),
            gtk::DialogFlags::MODAL,
            gtk::MessageType::Question,
            gtk::ButtonsType::None,
            &text,
        );
        dialog.set_title(&title);
        dialog.add_button(&no, gtk::ResponseType::Cancel);
        dialog.add_button(&yes, gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Cancel);
        dialog
    };
    let answer = if gtk::is_initialized_main_thread() {
        let dialog = made();
        let answer = dialog.run();
        // SAFETY: the dialog is this call's own and nothing else holds it.
        unsafe { dialog.destroy() };
        answer
    } else {
        let asked = on_loop(move || async move {
            let dialog = made();
            let answer = dialog.run_future().await;
            // SAFETY: the dialog is this call's own and nothing else holds it.
            unsafe { dialog.destroy() };
            answer
        });
        asked.unwrap_or(gtk::ResponseType::None)
    };
    answer == gtk::ResponseType::Accept
}
