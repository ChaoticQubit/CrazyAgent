use super::host::Wire;
use super::pane::Pane;
use super::turn::Waiting;
use kernel_processes::terminal::DESKTOP_VIEWS_MAX;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// The most native views open at once across all windows.
pub const VIEWS_MAX: usize = DESKTOP_VIEWS_MAX;

/// The most view events held while the host is busy further up the main thread's stack.
#[cfg(any(test, target_os = "macos", windows))]
pub const OUTBOX_MAX: usize = 64;

/// What a view last told its panel, so `mouse` and `behind` go out only on a change.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Told {
    pub mouse: bool,
    pub behind: bool,
}

/// One open native view: the window that opened it, its pane mirror, what it was told and has
/// not read, the grid last sent down its wire, its page place in CSS pixels with the page's viewport height, whether a page
/// overlay covers it, what it last told its page, the wheel's carried fraction, its wire and
/// its platform parts.
pub struct Entry<P> {
    pub window: String,
    pub pane: Pane,
    pub waiting: Waiting,
    pub asked: (u16, u16),
    pub rect: [f64; 4],
    pub viewport: f64,
    pub covered: bool,
    pub told: Told,
    pub carry: f64,
    pub wire: mpsc::Sender<Wire>,
    pub platform: P,
}

/// Every open native view by the id its page holds. Ids count from 1 and are never reused,
/// so late output for a view that left can never reach another view. `place` is the highest
/// place in the line of waiting views that was served.
pub struct Table<P> {
    views: HashMap<u64, Entry<P>>,
    next: u64,
    pub place: u64,
}

impl<P> Default for Table<P> {
    fn default() -> Self {
        Table {
            views: HashMap::new(),
            next: 1,
            place: 0,
        }
    }
}

impl<P> Table<P> {
    /// Whether no view may open now. Output: the answer.
    pub fn full(&self) -> bool {
        self.views.len() >= VIEWS_MAX
    }

    /// Whether no view is open. Output: the answer.
    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    /// Takes the next id. Output: an id never handed out before.
    pub fn fresh(&mut self) -> u64 {
        let id = self.next;
        self.next = self.next.checked_add(1).expect("ids never run out");
        assert!(id > 0 && self.next > id);
        id
    }

    /// Adds a view under its page id. Inputs: the page id and the entry.
    pub fn insert(&mut self, page: u64, entry: Entry<P>) {
        assert!(!self.full(), "the host checks the cap first");
        assert!(page > 0 && page < self.next);
        let held = self.views.insert(page, entry);
        assert!(held.is_none(), "page ids are never reused");
    }

    /// A view a window may act on: one it opened. Another window's view reads as unknown,
    /// so a page learns nothing of views it does not own. Inputs: the window label and the
    /// page id. Output: the entry, or `native_terminal_view_unknown`.
    pub fn owned(&mut self, window: &str, page: u64) -> Result<&mut Entry<P>, &'static str> {
        assert!(!window.is_empty());
        let entry = self
            .views
            .get_mut(&page)
            .filter(|entry| entry.window == window)
            .ok_or("native_terminal_view_unknown")?;
        assert_eq!(entry.window, window);
        Ok(entry)
    }

    /// A view by page id. Input: the page id. Output: the entry, if open.
    pub fn get_mut(&mut self, page: u64) -> Option<&mut Entry<P>> {
        self.views.get_mut(&page)
    }

    /// A view by page id, to read. Input: the page id. Output: the entry, if open.
    pub fn get(&self, page: u64) -> Option<&Entry<P>> {
        self.views.get(&page)
    }

    /// Takes a view out. Input: the page id. Output: the entry, if it was open.
    pub fn remove(&mut self, page: u64) -> Option<Entry<P>> {
        self.views.remove(&page)
    }

    /// The page ids of every open view. Output: the ids.
    pub fn pages(&self) -> Vec<u64> {
        self.views.keys().copied().collect()
    }

    /// The page ids of the views a window opened. Input: the window label. Output: the ids.
    pub fn pages_of(&self, window: &str) -> Vec<u64> {
        assert!(!window.is_empty());
        let pages: Vec<u64> = self
            .views
            .iter()
            .filter(|(_, entry)| entry.window == window)
            .map(|(page, _)| *page)
            .collect();
        assert!(pages.len() <= self.views.len());
        pages
    }

    /// The view to read next: the one that waits with the lowest place in the line. Input: the
    /// views to pass over. Output: its page id, if one waits.
    pub fn next_waiting(&self, passed: &[u64]) -> Option<u64> {
        let views = self.views.iter();
        let waits =
            views.filter(|(page, entry)| !entry.waiting.is_empty() && !passed.contains(page));
        let least = waits.min_by_key(|(page, entry)| (entry.waiting.place(), **page));
        least.map(|(page, _)| *page)
    }

    /// Whether a view matches. Input: the question.
    pub fn any(&self, asked: impl Fn(&Entry<P>) -> bool) -> bool {
        self.views.values().any(asked)
    }

    /// How long until the first of the views that wait for the end of an update is drawn anyway.
    /// Input: the time. Output: the wait, none when no view waits.
    pub fn held_for(&self, now: Instant) -> Option<Duration> {
        let waits = self.views.values();
        waits.filter_map(|entry| entry.pane.held_for(now)).min()
    }

    /// Every open view, to draw or restyle. Output: the entries.
    pub fn entries_mut(&mut self) -> impl Iterator<Item = (&u64, &mut Entry<P>)> {
        self.views.iter_mut()
    }
}

/// View events AppKit sent while the host was busy further up the main thread's stack, kept
/// in order for the outermost host call to apply as it ends, and the views whose event
/// found it full, which the host ends as overflowed.
pub struct Outbox<T> {
    queue: VecDeque<(u64, T)>,
    over: Vec<u64>,
}

impl<T> Default for Outbox<T> {
    fn default() -> Self {
        Outbox {
            queue: VecDeque::new(),
            over: Vec::new(),
        }
    }
}

impl<T> Outbox<T> {
    /// Keeps one event. Inputs: the page id and the event. Output: whether it was kept; a
    /// full outbox keeps nothing and marks the view overflowed.
    #[cfg(any(test, target_os = "macos", windows))]
    pub fn push(&mut self, page: u64, event: T) -> bool {
        assert!(page > 0);
        if self.queue.len() >= OUTBOX_MAX {
            if !self.over.contains(&page) && self.over.len() < VIEWS_MAX {
                self.over.push(page);
            }
            return false;
        }
        self.queue.push_back((page, event));
        assert!(self.queue.len() <= OUTBOX_MAX);
        true
    }

    /// Takes every kept event, oldest first, and the overflowed views. Output: both.
    pub fn take(&mut self) -> (Vec<(u64, T)>, Vec<u64>) {
        let taken: Vec<(u64, T)> = self.queue.drain(..).collect();
        let over = std::mem::take(&mut self.over);
        assert!(self.queue.is_empty() && self.over.is_empty());
        assert!(over.len() <= VIEWS_MAX);
        (taken, over)
    }
}

/// What a view must tell its panel after a change: mouse reporting turned on or off, or the
/// view scrolled off or back to the bottom. Inputs: what it told last and what holds now.
/// Output: (mouse, behind), each only when it changed.
pub fn changes(told: Told, now: Told) -> (Option<bool>, Option<bool>) {
    let mouse = (told.mouse != now.mouse).then_some(now.mouse);
    let behind = (told.behind != now.behind).then_some(now.behind);
    assert!(mouse.is_none() || told.mouse != now.mouse);
    assert!(behind.is_none() || told.behind != now.behind);
    (mouse, behind)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn entry(window: &str) -> Entry<()> {
        let (wire, _) = mpsc::channel(1);
        Entry {
            window: window.into(),
            pane: Pane::new(true),
            waiting: Waiting::default(),
            wire,
            asked: (80, 24),
            rect: [0.0, 0.0, 100.0, 50.0],
            viewport: 800.0,
            covered: false,
            told: Told::default(),
            carry: 0.0,
            platform: (),
        }
    }

    #[test]
    fn another_windows_view_reads_as_unknown() {
        let mut table = Table::default();
        let page = table.fresh();
        table.insert(page, entry("main"));
        assert!(table.owned("main", page).is_ok());
        assert_eq!(
            table.owned("wall-1", page).err(),
            Some("native_terminal_view_unknown")
        );
        assert_eq!(
            table.owned("main", page + 1).err(),
            Some("native_terminal_view_unknown")
        );
    }

    #[test]
    fn the_cap_holds_and_ids_are_never_reused() {
        let mut table = Table::default();
        let mut seen = std::collections::HashSet::new();
        while !table.full() {
            let page = table.fresh();
            assert!(seen.insert(page));
            table.insert(page, entry("main"));
        }
        assert_eq!(table.pages().len(), VIEWS_MAX);
        let first = *seen.iter().min().expect("ids");
        assert!(table.remove(first).is_some());
        assert!(!table.full());
        assert!(!seen.contains(&table.fresh()));
    }

    #[test]
    fn a_full_outbox_keeps_nothing_more_and_keeps_order() {
        let mut outbox = Outbox::default();
        for at in 0..OUTBOX_MAX {
            assert!(outbox.push(1, at));
        }
        assert!(!outbox.push(2, OUTBOX_MAX));
        assert!(!outbox.push(2, OUTBOX_MAX + 1));
        let (taken, over) = outbox.take();
        assert_eq!(taken.len(), OUTBOX_MAX);
        assert!(
            taken
                .iter()
                .enumerate()
                .all(|(at, (page, n))| *page == 1 && *n == at)
        );
        assert_eq!(over, vec![2]);
        let (none, clear) = outbox.take();
        assert!(none.is_empty() && clear.is_empty());
    }

    #[test]
    fn a_window_knows_its_own_views() {
        let mut table = Table::default();
        let (one, two) = (table.fresh(), table.fresh());
        table.insert(one, entry("main"));
        table.insert(two, entry("wall-1"));
        assert_eq!(table.pages_of("wall-1"), vec![two]);
        assert_eq!(table.pages_of("main"), vec![one]);
        assert!(table.pages_of("wall-2").is_empty());
        assert!(table.remove(one).is_some());
        assert!(table.pages_of("main").is_empty() && !table.is_empty());
    }

    #[test]
    fn mouse_and_behind_are_told_only_on_a_change() {
        let before = Told::default();
        assert_eq!(changes(before, before), (None, None));
        let now = Told {
            mouse: true,
            behind: false,
        };
        assert_eq!(changes(before, now), (Some(true), None));
        let back = Told {
            mouse: true,
            behind: true,
        };
        assert_eq!(changes(now, back), (None, Some(true)));
    }
}
