//! The questions the shell asks outside its page on Linux, in dialogs of the library that draws
//! its window, so no other program has to be installed for them.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::mpsc;

use gtk::glib;
use gtk::prelude::*;
use host_client::picker::{DIALOG_WAIT, FAILED, Title};

use crate::gtk_picks::{opened_since, picked_folder};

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
/// `folder_name_unreadable` for a folder whose path is no text, `folder_dialog_failed` when the
/// dialog named no folder or the app is closing.
pub fn folder(title: Title) -> Result<Option<String>, &'static str> {
    on_loop(move || pick(title)).unwrap_or(Err(FAILED))
}

/// The file dialogs of the app's own windows that are open now.
fn choosers() -> Vec<gtk::FileChooserDialog> {
    gtk::Window::list_toplevels()
        .into_iter()
        .filter_map(|window| window.downcast().ok())
        .collect()
}

/// The folder dialog itself, on GTK's loop. Input and output: as [`folder`].
async fn pick(title: Title) -> Result<Option<String>, &'static str> {
    let before = choosers();
    let dialog = gtk::FileChooserNative::new(
        Some(title.words()),
        window().as_ref(),
        gtk::FileChooserAction::SelectFolder,
        Some("Choose"),
        Some("Cancel"),
    );
    dialog.set_modal(true);
    let (typed, mut entered) = tokio::sync::mpsc::unbounded_channel();
    for window in opened_since(&before, choosers()) {
        take_as_typed(&window, &typed);
    }
    let picked = tokio::select! {
        answer = dialog.run_future() => {
            (answer == gtk::ResponseType::Accept).then(|| dialog.filename())
        }
        Some(path) = entered.recv() => Some(Some(path)),
        () = glib::timeout_future(DIALOG_WAIT) => None,
    };
    dialog.destroy();
    let Some(picked) = picked else {
        return Ok(None);
    };
    picked_folder(picked)
}

/// Makes a path the owner types into the folder dialog count as it stands. GTK writes the only
/// folder inside a typed one after it, hidden ones too, and may still do so once Enter was
/// pressed, and would then answer that folder. Here it writes nothing by itself, its list and the
/// Tab key still offer names, and Enter on a folder that exists answers it at once. Inputs: the
/// dialog and where such a folder goes.
fn take_as_typed(
    dialog: &gtk::FileChooserDialog,
    typed: &tokio::sync::mpsc::UnboundedSender<PathBuf>,
) {
    let known = RefCell::new(None);
    let typed = typed.clone();
    dialog.connect_set_focus(move |dialog, focus| {
        let Some(entry) = focus.and_then(|widget| widget.downcast_ref::<gtk::Entry>()) else {
            return;
        };
        let Some(completion) = entry.completion() else {
            return;
        };
        if known
            .replace(Some(entry.downgrade()))
            .and_then(|was| was.upgrade())
            .as_ref()
            == Some(entry)
        {
            return;
        }
        completion.connect_insert_prefix(|_, _| glib::Propagation::Stop);
        let (dialog, typed) = (dialog.downgrade(), typed.clone());
        entry.connect_activate(move |entry| {
            let within = dialog.upgrade().and_then(|dialog| dialog.current_folder());
            if let Some(folder) = typed_folder(&entry.text(), within) {
                entry.stop_signal_emission_by_name("activate");
                let _ = typed.send(folder);
            }
        });
    });
}

/// The folder a typed text names. Inputs: the text and the folder the dialog shows, if any, which
/// a relative path starts from. Output: its path with no slash at its end, or none when there is
/// no such folder.
fn typed_folder(text: &str, within: Option<PathBuf>) -> Option<PathBuf> {
    let path = match text.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            glib::home_dir().join(rest.trim_start_matches('/'))
        }
        _ if text.is_empty() => return None,
        _ if text.starts_with('/') => PathBuf::from(text),
        _ => within?.join(text),
    };
    path.is_dir().then(|| path.components().collect())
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;
    use std::time::Duration;

    const QUIET: Duration = Duration::from_millis(600);
    const SCREEN: &str = "needs a screen, run by name under Xvfb or sway";

    /// The first widget below one that a test holds for.
    fn below(widget: &gtk::Widget, holds: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
        if holds(widget) {
            return Some(widget.clone());
        }
        let mut kids = Vec::new();
        widget
            .downcast_ref::<gtk::Container>()?
            .forall(|kid| kids.push(kid.clone()));
        kids.iter().find_map(|kid| below(kid, holds))
    }

    /// Opens the folder dialog, lets an owner's hand do its work in it and gives the answer.
    /// Input: what the hand does once the dialog stands.
    fn answered(hand: impl FnOnce(gtk::FileChooserDialog) + 'static) -> Option<String> {
        glib::MainContext::default().block_on(async {
            let works = async {
                glib::timeout_future(QUIET).await;
                let dialog = gtk::Window::list_toplevels()
                    .into_iter()
                    .filter(|window| window.is_visible())
                    .find_map(|window| window.downcast::<gtk::FileChooserDialog>().ok())
                    .expect("the folder dialog is on the screen");
                hand(dialog);
                std::future::pending::<()>().await;
            };
            tokio::select! {
                answer = pick(Title::KeepPlace) => answer.expect("a folder dialog"),
                () = works => unreachable!("the hand never ends"),
                () = glib::timeout_future(QUIET * 10) => panic!("the dialog gave no answer"),
            }
        })
    }

    /// Presses the button that answers, as the owner does.
    fn choose(dialog: &gtk::FileChooserDialog) {
        let button = below(dialog.upcast_ref(), &|widget| {
            let button = widget.downcast_ref::<gtk::Button>();
            button.and_then(ButtonExt::label).as_deref() == Some("Choose")
        });
        let button = button
            .expect("the button that answers")
            .downcast::<gtk::Button>();
        let button = button.expect("a button");
        assert!(button.is_sensitive(), "the button takes a press");
        button.grab_focus();
        button.clicked();
    }

    /// Types into the dialog's own field letter by letter and, a while after, goes on. Inputs:
    /// the dialog, the text and what comes next with the field.
    fn typed(
        dialog: &gtk::FileChooserDialog,
        text: &str,
        next: impl FnOnce(&gtk::FileChooserDialog, &gtk::Entry) + 'static,
    ) {
        let chooser = below(dialog.upcast_ref(), &|widget| {
            widget.is::<gtk::FileChooserWidget>()
        });
        let (first, rest) = text.split_at(1);
        chooser
            .expect("the chooser")
            .emit_by_name::<()>("location-popup", &[&first]);
        let (dialog, rest) = (dialog.clone(), rest.to_owned());
        glib::MainContext::default().spawn_local(async move {
            let entry = GtkWindowExt::focused_widget(&dialog).expect("a field with the keys");
            let entry = entry
                .downcast::<gtk::Entry>()
                .expect("the field for a path");
            for letter in rest.chars() {
                entry.emit_insert_at_cursor(&letter.to_string());
                glib::timeout_future(Duration::from_millis(12)).await;
            }
            glib::timeout_future(QUIET).await;
            next(&dialog, &entry);
        });
    }

    fn holds(answer: Option<String>, meant: &Path) {
        assert_eq!(answer.as_deref(), meant.to_str());
    }

    #[test]
    #[ignore = "needs a screen, run by name under Xvfb or sway"]
    fn the_folder_an_owner_means_is_the_one_the_dialog_answers() {
        gtk::init().expect(SCREEN);
        let home = tempfile::tempdir().expect("a folder");
        let root = home.path().canonicalize().expect("its path");
        let project = root.join("code/first");
        fs::create_dir_all(project.join(".git")).expect("a repository");
        fs::create_dir_all(root.join("one/only")).expect("a folder with one folder in it");
        let text = project.to_str().expect("a path of text").to_owned();
        for after in ["", "/"] {
            let text = format!("{text}{after}");
            let entered = text.clone();
            holds(
                answered(move |dialog| typed(&dialog, &entered, |_, entry| entry.emit_activate())),
                &project,
            );
            holds(
                answered(move |dialog| typed(&dialog, &text, |dialog, _| choose(dialog))),
                &project,
            );
        }
        let one = root.join("one");
        let text = one.to_str().expect("a path of text").to_owned();
        holds(
            answered(move |dialog| typed(&dialog, &text, |_, entry| entry.emit_activate())),
            &one,
        );
        for opened in [&project, &one] {
            let folder = opened.clone();
            let answer = answered(move |dialog| {
                dialog.set_current_folder(&folder);
                glib::timeout_add_local_once(QUIET, move || choose(&dialog));
            });
            holds(answer, opened);
        }
        let listed = project.clone();
        holds(
            answered(move |dialog| {
                dialog.select_filename(&listed);
                glib::timeout_add_local_once(QUIET, move || choose(&dialog));
            }),
            &project,
        );
        assert_eq!(
            answered(|dialog| dialog.response(gtk::ResponseType::Cancel)),
            None
        );
    }

    #[test]
    fn a_typed_path_names_a_folder_only_when_it_is_there() {
        let home = tempfile::tempdir().expect("a folder");
        let root = home.path();
        fs::create_dir(root.join("first")).expect("a folder in it");
        fs::write(root.join("notes"), "").expect("a file in it");
        let whole = format!("{}/first", root.display());
        for text in [whole.clone(), format!("{whole}/"), format!("{whole}//")] {
            assert_eq!(typed_folder(&text, None), Some(root.join("first")));
        }
        let within = || Some(root.to_path_buf());
        assert_eq!(typed_folder("first", within()), Some(root.join("first")));
        assert_eq!(typed_folder("~", None), Some(glib::home_dir()));
        for text in ["", "notes", "second", "~nobody"] {
            assert_eq!(typed_folder(text, within()), None, "{text}");
        }
        assert_eq!(typed_folder("first", None), None);
    }
}
