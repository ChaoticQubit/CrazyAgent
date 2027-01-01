use super::super::codec::COPY_BYTES_MAX;

/// A board of the desktop: the clipboard, which Copy fills and Paste reads, or the primary
/// selection, which a middle click pastes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Board {
    Clipboard,
    Primary,
}

/// What takes a board's answer: its text, or none when it holds no text.
pub type Answer = Box<dyn FnOnce(Option<&str>)>;

/// Where the text lives and who knows whether the owner is pressing something.
pub trait Boards {
    /// Whether the system is handing over a key or a button the owner just pressed. Output:
    /// the answer.
    fn pressing(&self) -> bool;

    /// Asks for a board's text and never waits for it. Inputs: the board and what takes the
    /// answer, at once or later.
    fn ask(&self, board: Board, answer: Answer);

    /// Puts text on the clipboard in place of what it held. Input: the text. Output: whether
    /// it was handed over.
    fn put(&self, text: &str) -> bool;
}

/// The boards the views copy to and paste from. Text goes either way only at 1 to
/// `COPY_BYTES_MAX` bytes.
pub struct Clip {
    boards: Box<dyn Boards>,
}

/// Text as a copy or a paste takes it. Input: the text. Output: whether it is 1 to
/// `COPY_BYTES_MAX` bytes.
fn fits(text: &str) -> bool {
    !text.is_empty() && text.len() <= COPY_BYTES_MAX
}

impl Clip {
    /// The views' boards over what holds them. Input: it. Output: the boards.
    pub fn over(boards: impl Boards + 'static) -> Clip {
        Clip {
            boards: Box::new(boards),
        }
    }

    /// Puts plain text on the clipboard for the owner's Copy. Input: the text. Output: whether
    /// it was handed over; empty or oversized text is not.
    pub fn write(&self, text: &str) -> bool {
        fits(text) && self.boards.put(text)
    }

    /// Puts plain text on the clipboard for the page's own Copy command, the same write. Input:
    /// the text. Output: whether it was handed over.
    pub fn write_command(&self, text: &str) -> bool {
        self.write(text)
    }

    /// Asks a board for its text while the owner's key or click that wants it is being handled,
    /// and for nothing outside one. Inputs: the board and what takes the text, which is called
    /// at most once, with none for a board that holds no text, or empty or oversized text.
    /// Output: whether the board was asked.
    pub fn read(&self, board: Board, take: impl FnOnce(Option<String>) + 'static) -> bool {
        let pressing = self.boards.pressing();
        if pressing {
            self.ask(board, take);
        }
        pressing
    }

    /// Asks the clipboard for its text for the page's own Paste, which the owner clicks in the
    /// page and which comes as a command, with no key or click of the system's. Input: what
    /// takes the text, as `read` calls it.
    pub fn read_command(&self, take: impl FnOnce(Option<String>) + 'static) {
        self.ask(Board::Clipboard, take);
    }

    fn ask(&self, board: Board, take: impl FnOnce(Option<String>) + 'static) {
        let answer = move |text: Option<&str>| {
            take(text.filter(|text| fits(text)).map(str::to_owned));
        };
        self.boards.ask(board, Box::new(answer));
    }
}

/// The boards on GTK's thread.
#[cfg(target_os = "linux")]
pub mod desktop {
    use super::super::caught;
    use super::{Answer, Board, Boards, Clip};
    use gtk::gdk::{self, EventType};
    use gtk::prelude::GtkSettingsExt;
    use std::cell::RefCell;

    /// Whether an event is the owner pressing a key or a button. Input: its type. Output: the
    /// answer.
    fn presses(kind: EventType) -> bool {
        matches!(kind, EventType::KeyPress | EventType::ButtonPress)
    }

    /// Whether GTK is handing over such an event now. Output: the answer.
    fn pressing() -> bool {
        gtk::current_event().is_some_and(|event| presses(event.event_type()))
    }

    /// Whether the desktop's own setting lets a middle click paste. Output: the answer, yes
    /// with no settings to read.
    fn middle_click_pastes() -> bool {
        gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_primary_paste())
    }

    /// The desktop's boards. GTK answers from its main loop, or at once for text of this app.
    pub struct Desktop;

    impl Boards for Desktop {
        fn pressing(&self) -> bool {
            pressing()
        }

        fn ask(&self, board: Board, answer: Answer) {
            let atom = match board {
                Board::Clipboard => gdk::SELECTION_CLIPBOARD,
                Board::Primary if middle_click_pastes() => gdk::SELECTION_PRIMARY,
                Board::Primary => return answer(None),
            };
            gtk::Clipboard::get(&atom).request_text(move |_, text| {
                caught((), || answer(text));
            });
        }

        fn put(&self, text: &str) -> bool {
            gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD).set_text(text);
            true
        }
    }

    /// A clipboard in process memory and an empty primary selection.
    #[derive(Default)]
    pub struct Private {
        held: RefCell<Option<String>>,
    }

    impl Boards for Private {
        fn pressing(&self) -> bool {
            pressing()
        }

        fn ask(&self, board: Board, answer: Answer) {
            let held = self.held.borrow().clone();
            answer(held.as_deref().filter(|_| board == Board::Clipboard));
        }

        fn put(&self, text: &str) -> bool {
            *self.held.borrow_mut() = Some(text.to_owned());
            true
        }
    }

    impl Clip {
        /// The views' boards: ones in process memory for rows and driven builds, so a driven
        /// copy or paste never touches the owner's, else the desktop's. Output: them.
        pub fn new() -> Clip {
            if cfg!(any(test, feature = "native-webdriver")) {
                Clip::over(Private::default())
            } else {
                Clip::over(Desktop)
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::rc::Rc;

        #[test]
        fn only_a_key_or_a_button_going_down_is_the_owner_asking() {
            assert!(presses(EventType::KeyPress) && presses(EventType::ButtonPress));
            for other in [
                EventType::KeyRelease,
                EventType::ButtonRelease,
                EventType::MotionNotify,
                EventType::Scroll,
                EventType::FocusChange,
                EventType::OwnerChange,
                EventType::Expose,
            ] {
                assert!(!presses(other), "{other:?}");
            }
        }

        #[test]
        fn a_driven_build_and_a_row_keep_their_copies_in_the_process() {
            let clip = Clip::new();
            assert!(clip.write("one"));
            let taken = Rc::new(RefCell::new(None));
            let into = Rc::clone(&taken);
            clip.read_command(move |text| *into.borrow_mut() = text);
            assert_eq!(taken.borrow().as_deref(), Some("one"));
            let primary = Rc::new(RefCell::new(Some("unanswered".to_owned())));
            let into = Rc::clone(&primary);
            let answer = move |text: Option<&str>| *into.borrow_mut() = text.map(str::to_owned);
            Private::default().ask(Board::Primary, Box::new(answer));
            assert_eq!(*primary.borrow(), None);
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// Boards that hold their answers back until they are told to give them.
    #[derive(Default)]
    pub struct Slow {
        pub pressing: Cell<bool>,
        pub asked: RefCell<Vec<(Board, Answer)>>,
        pub held: RefCell<Option<String>>,
    }

    impl Boards for Rc<Slow> {
        fn pressing(&self) -> bool {
            self.pressing.get()
        }

        fn ask(&self, board: Board, answer: Answer) {
            self.asked.borrow_mut().push((board, answer));
        }

        fn put(&self, text: &str) -> bool {
            *self.held.borrow_mut() = Some(text.to_owned());
            true
        }
    }

    impl Slow {
        /// Answers the oldest question still open. Input: the text, or none.
        pub fn answer(&self, text: Option<&str>) {
            let (_, answer) = self.asked.borrow_mut().remove(0);
            answer(text);
        }
    }

    type Taken = Rc<RefCell<Vec<Option<String>>>>;

    fn slow() -> (Rc<Slow>, Clip, Taken) {
        let slow = Rc::new(Slow::default());
        let clip = Clip::over(Rc::clone(&slow));
        (slow, clip, Taken::default())
    }

    fn into(taken: &Taken) -> impl FnOnce(Option<String>) + 'static {
        let taken = Rc::clone(taken);
        move |text| taken.borrow_mut().push(text)
    }

    #[test]
    fn a_paste_without_an_owner_key_reads_nothing() {
        let (slow, clip, taken) = slow();
        for board in [Board::Clipboard, Board::Primary] {
            assert!(!clip.read(board, into(&taken)), "{board:?} with no key");
        }
        assert!(slow.asked.borrow().is_empty(), "no board was asked");
        slow.pressing.set(true);
        assert!(clip.read(Board::Clipboard, into(&taken)));
        slow.pressing.set(false);
        assert_eq!(slow.asked.borrow().len(), 1);
        slow.answer(Some("one"));
        assert_eq!(*taken.borrow(), [Some("one".to_owned())]);
    }
    #[test]
    fn the_pages_own_paste_asks_the_clipboard_with_no_key() {
        let (slow, clip, taken) = slow();
        clip.read_command(into(&taken));
        assert_eq!(slow.asked.borrow()[0].0, Board::Clipboard);
        assert!(taken.borrow().is_empty(), "the answer is not waited for");
        slow.answer(Some("two"));
        assert_eq!(*taken.borrow(), [Some("two".to_owned())]);
    }

    #[test]
    fn text_goes_either_way_at_one_to_the_most_bytes() {
        let (slow, clip, taken) = slow();
        slow.pressing.set(true);
        let most = "x".repeat(COPY_BYTES_MAX);
        let over = format!("{most}x");
        for (text, kept) in [
            (None, false),
            (Some(""), false),
            (Some("a"), true),
            (Some(most.as_str()), true),
            (Some(over.as_str()), false),
        ] {
            assert!(clip.read(Board::Clipboard, into(&taken)));
            slow.answer(text);
            let got = taken.borrow_mut().pop().expect("every answer is told");
            assert_eq!(got.as_deref(), text.filter(|_| kept));
        }
        assert!(!clip.write("") && !clip.write(&over));
        assert_eq!(*slow.held.borrow(), None);
        assert!(clip.write(&most));
        assert!(clip.write_command("copied"));
        assert_eq!(slow.held.borrow().as_deref(), Some("copied"));
    }
}
