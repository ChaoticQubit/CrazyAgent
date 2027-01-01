use std::rc::Rc;

use super::super::codec::COPY_BYTES_MAX;

/// A board of the desktop: the clipboard, which Copy fills and Paste reads, or the primary
/// selection, which selecting with the mouse fills and a middle click pastes.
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

    /// Whether the system is handing over a button the owner just let go of. Output: the answer.
    fn letting_go(&self) -> bool;

    /// Whether the desktop's own settings let the owner paste from a board. Input: the board.
    /// Output: the answer.
    fn pastes(&self, board: Board) -> bool;

    /// Asks for a board's text and never waits for it. Inputs: the board and what takes the
    /// answer, at once or later.
    fn ask(&self, board: Board, answer: Answer);

    /// Puts text on a board in place of what it held. Inputs: the board and the text. Output:
    /// whether it was handed over.
    fn put(&self, board: Board, text: &str) -> bool;
}

/// The boards the views copy to and paste from, which its clones share. Text goes either way only at 1 to
/// `COPY_BYTES_MAX` bytes.
#[derive(Clone)]
pub struct Clip {
    boards: Rc<dyn Boards>,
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
            boards: Rc::new(boards),
        }
    }

    /// Puts plain text on the clipboard for the owner's Copy. Input: the text. Output: whether
    /// it was handed over; empty or oversized text is not.
    pub fn write(&self, text: &str) -> bool {
        fits(text) && self.boards.put(Board::Clipboard, text)
    }

    /// Puts the text the owner selected with the mouse on the primary selection, while the
    /// button that ended the selection is being handled and never else. Input: the text. Output:
    /// whether it was handed over; empty or oversized text is not. A Wayland compositor with no
    /// primary selection keeps it from other apps, and the views of this one still paste it.
    pub fn select(&self, text: &str) -> bool {
        self.boards.letting_go() && fits(text) && self.boards.put(Board::Primary, text)
    }

    /// Puts plain text on the clipboard for the page's own Copy command, the same write. Input:
    /// the text. Output: whether it was handed over.
    pub fn write_command(&self, text: &str) -> bool {
        self.write(text)
    }

    /// Asks a board for its text while the owner's key or click that wants it is being handled,
    /// and for nothing outside one or when the desktop's settings are against it. Inputs: the board and what takes the text, which is called
    /// at most once, with none for a board that holds no text, or empty or oversized text.
    /// Output: whether the board was asked.
    pub fn read(&self, board: Board, take: impl FnOnce(Option<String>) + 'static) -> bool {
        let asks = self.boards.pressing() && self.boards.pastes(board);
        if asks {
            self.ask(board, take);
        }
        asks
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

    /// The type of the event GTK is handing over now. Output: it, or none outside one.
    fn now() -> Option<EventType> {
        gtk::current_event().map(|event| event.event_type())
    }

    fn atom(board: Board) -> gdk::Atom {
        match board {
            Board::Clipboard => gdk::SELECTION_CLIPBOARD,
            Board::Primary => gdk::SELECTION_PRIMARY,
        }
    }

    /// Whether the desktop's own setting lets a middle click paste. Output: the answer, yes
    /// with no settings to read.
    fn middle_click_pastes() -> bool {
        gtk::Settings::default().is_none_or(|settings| settings.is_gtk_enable_primary_paste())
    }

    /// Whether the display has a keyboard or a pointer. GTK's boards on Wayland belong to one and
    /// are not to be used without. Output: the answer.
    fn seated() -> bool {
        gdk::Display::default().is_some_and(|display| display.default_seat().is_some())
    }

    /// The desktop's boards, which hold nothing on a display with no seat. GTK answers from its main loop, or at once for text of this app.
    pub struct Desktop;

    impl Boards for Desktop {
        fn pressing(&self) -> bool {
            now().is_some_and(presses)
        }

        fn letting_go(&self) -> bool {
            now() == Some(EventType::ButtonRelease)
        }

        fn pastes(&self, board: Board) -> bool {
            board == Board::Clipboard || middle_click_pastes()
        }

        fn ask(&self, board: Board, answer: Answer) {
            if !seated() {
                return answer(None);
            }
            gtk::Clipboard::get(&atom(board)).request_text(move |_, text| {
                caught((), || answer(text));
            });
        }

        fn put(&self, board: Board, text: &str) -> bool {
            let seated = seated();
            if seated {
                gtk::Clipboard::get(&atom(board)).set_text(text);
            }
            seated
        }
    }

    /// A clipboard and a primary selection in process memory.
    #[derive(Default)]
    pub struct Private {
        clipboard: RefCell<Option<String>>,
        primary: RefCell<Option<String>>,
    }

    impl Private {
        fn held(&self, board: Board) -> &RefCell<Option<String>> {
            match board {
                Board::Clipboard => &self.clipboard,
                Board::Primary => &self.primary,
            }
        }
    }

    impl Boards for Private {
        fn pressing(&self) -> bool {
            now().is_some_and(presses)
        }

        fn letting_go(&self) -> bool {
            now() == Some(EventType::ButtonRelease)
        }

        fn pastes(&self, _: Board) -> bool {
            true
        }

        fn ask(&self, board: Board, answer: Answer) {
            let held = self.held(board).borrow().clone();
            answer(held.as_deref());
        }

        fn put(&self, board: Board, text: &str) -> bool {
            *self.held(board).borrow_mut() = Some(text.to_owned());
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
            let private = Private::default();
            assert!(private.put(Board::Primary, "two"));
            for (board, holds) in [(Board::Primary, Some("two")), (Board::Clipboard, None)] {
                let held = Rc::new(RefCell::new(Some("unanswered".to_owned())));
                let into = Rc::clone(&held);
                let answer = move |text: Option<&str>| *into.borrow_mut() = text.map(str::to_owned);
                private.ask(board, Box::new(answer));
                assert_eq!(held.borrow().as_deref(), holds, "{board:?}");
            }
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
        pub letting_go: Cell<bool>,
        pub refused: Cell<Option<Board>>,
        pub asked: RefCell<Vec<(Board, Answer)>>,
        pub held: RefCell<Option<(Board, String)>>,
    }

    impl Boards for Rc<Slow> {
        fn pressing(&self) -> bool {
            self.pressing.get()
        }

        fn letting_go(&self) -> bool {
            self.letting_go.get()
        }

        fn pastes(&self, board: Board) -> bool {
            self.refused.get() != Some(board)
        }

        fn ask(&self, board: Board, answer: Answer) {
            self.asked.borrow_mut().push((board, answer));
        }

        fn put(&self, board: Board, text: &str) -> bool {
            *self.held.borrow_mut() = Some((board, text.to_owned()));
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
        slow.refused.set(Some(Board::Primary));
        assert!(!clip.read(Board::Primary, into(&taken)), "a setting");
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
        let held = Some((Board::Clipboard, "copied".to_owned()));
        assert_eq!(*slow.held.borrow(), held);
    }

    #[test]
    fn a_selection_goes_on_the_primary_board_only_as_the_owner_lets_go_of_a_button() {
        let (slow, clip, _) = slow();
        slow.pressing.set(true);
        assert!(!clip.select("word"), "no button went up");
        slow.letting_go.set(true);
        assert!(!clip.select(""));
        assert!(!clip.select(&"x".repeat(COPY_BYTES_MAX + 1)));
        assert_eq!(*slow.held.borrow(), None);
        assert!(clip.select("word"));
        let held = Some((Board::Primary, "word".to_owned()));
        assert_eq!(*slow.held.borrow(), held);
    }
}
