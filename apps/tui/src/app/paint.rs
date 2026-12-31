//! Drawing that holds where a terminal gives a character other cells than the app counts.

use std::io::{self, Write};

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::terminal::{Clear, ClearType, DisableLineWrap, EnableLineWrap};
use crossterm::{execute, queue};
use ratatui::backend::{Backend, ClearType as Region, CrosstermBackend, WindowSize};
use ratatui::buffer::Cell;
use ratatui::layout::{Position, Size};

use crate::text::{Draws, width};

/// Draws each changed row whole, with the cursor set again after every character that is not
/// plain ASCII, so a character of another width moves nothing after it and leaves nothing old
/// beside it. Lines wrap at the screen's end only between two frames, never inside one.
pub(super) struct Painter<W: Write> {
    out: W,
    /// The rows as they were last sent.
    rows: Vec<Vec<Cell>>,
}

impl<W: Write> Painter<W> {
    /// A painter for an empty screen. Input: where the terminal reads.
    pub(super) fn new(out: W) -> Self {
        let rows = Vec::new();
        Self { out, rows }
    }

    /// Takes one cell in. Inputs: its place and itself.
    fn take(&mut self, x: usize, y: usize, cell: &Cell) {
        if self.rows.len() <= y {
            self.rows.resize_with(y + 1, Vec::new);
        }
        let row = &mut self.rows[y];
        if row.len() <= x {
            row.resize(x + 1, Cell::EMPTY);
        }
        row[x] = cell.clone();
    }
}

/// Adds the cells of one row in the order they are sent: a run of characters that are not plain
/// ASCII goes over blanks. An empty cell where the next one goes makes the backend set the
/// cursor there. Inputs: the row, its number and the cells so far. Output: none.
fn lay_row(row: &[Cell], y: u16, sent: &mut Vec<(u16, u16, Cell)>) {
    let place = |x: usize| u16::try_from(x).expect("a screen has fewer cells");
    let plain = |x: usize| row[x].symbol().len() == 1;
    let after = |x: usize| (x + width(row[x].symbol()).max(1)).min(row.len());
    let (mut x, mut blank_to, mut adrift) = (0, 0, false);
    while x < row.len() {
        if !plain(x) && x >= blank_to {
            blank_to = x;
            while blank_to < row.len() && !plain(blank_to) {
                blank_to = after(blank_to);
            }
            sent.extend((x..blank_to).map(|at| (place(at), y, with_symbol(&row[at], " "))));
        } else if adrift {
            sent.push((place(x), y, with_symbol(&row[x], "")));
        }
        sent.push((place(x), y, row[x].clone()));
        adrift = !plain(x) && after(x) == x + 1;
        x = after(x);
    }
}

fn with_symbol(cell: &Cell, symbol: &str) -> Cell {
    let mut other = cell.clone();
    other.set_symbol(symbol);
    other
}

impl<W: Write> Backend for Painter<W> {
    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        let mut changed = Vec::new();
        for (x, y, cell) in content {
            self.take(usize::from(x), usize::from(y), cell);
            if changed.last() != Some(&y) {
                changed.push(y);
            }
        }
        if changed.is_empty() {
            return Ok(());
        }
        let mut sent = Vec::new();
        for y in changed {
            lay_row(&self.rows[usize::from(y)], y, &mut sent);
        }
        let mut frame = Vec::new();
        queue!(frame, DisableLineWrap)?;
        CrosstermBackend::new(&mut frame).draw(sent.iter().map(|(x, y, cell)| (*x, *y, cell)))?;
        queue!(frame, EnableLineWrap)?;
        self.out.write_all(&frame)
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        execute!(self.out, Hide)
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        execute!(self.out, Show)
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        crossterm::cursor::position().map(Position::from)
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let Position { x, y } = position.into();
        execute!(self.out, MoveTo(x, y))
    }

    fn clear(&mut self) -> io::Result<()> {
        self.rows.clear();
        execute!(self.out, Clear(ClearType::All))
    }

    fn clear_region(&mut self, region: Region) -> io::Result<()> {
        self.rows.clear();
        CrosstermBackend::new(&mut self.out).clear_region(region)
    }

    fn size(&self) -> io::Result<Size> {
        crossterm::terminal::size().map(|(width, height)| Size { width, height })
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        CrosstermBackend::new(&mut self.out).window_size()
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Drops what waits in this terminal's input, such as the replies to a program that ran before.
/// Output: none, or why the terminal could not be opened or asked.
pub(super) fn drop_waiting() -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::IsTerminal as _;
        let stdin = io::stdin();
        match stdin.is_terminal() {
            true => drop_waiting_in(&stdin),
            false => drop_waiting_in(&std::fs::File::open("/dev/tty")?),
        }
    }
    #[cfg(not(unix))]
    Ok(())
}

#[cfg(unix)]
fn drop_waiting_in(terminal: &impl std::os::fd::AsFd) -> io::Result<()> {
    use rustix::termios::{QueueSelector, tcflush};
    Ok(tcflush(terminal, QueueSelector::IFlush)?)
}

/// Finds out how this terminal draws what terminals differ on, by drawing a little of it on an
/// empty screen and asking where the cursor went. Inputs: the terminal, what drops the input
/// that waits before the first question and the question for the cursor's column and row.
/// Output: the answer; one that does not come, or that input that
/// could not be dropped may stand before, counts as uneven.
pub(super) fn ask_draws(
    out: &mut impl Write,
    drop_waiting: impl FnOnce() -> io::Result<()>,
    mut cursor: impl FnMut() -> io::Result<(u16, u16)>,
) -> io::Result<Draws> {
    const NARROW: &str = "α─•→…é";
    const JOINED: [&str; 4] = [
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}",
        "\u{1f44d}\u{1f3fd}",
        "\u{1f1e9}\u{1f1ea}",
        "\u{1112}\u{1161}\u{11ab}",
    ];
    let mut fits = |text: &str| -> io::Result<Option<bool>> {
        queue!(out, MoveTo(0, 0))?;
        write!(out, "{text}")?;
        out.flush()?;
        let found = cursor().ok();
        Ok(found.map(|(x, y)| y == 0 && usize::from(x) == width(text)))
    };
    let narrow = match drop_waiting() {
        Ok(()) => fits(NARROW)?,
        Err(_) => None,
    };
    let joined = match narrow {
        None => None,
        Some(_) => fits(&JOINED.concat())?,
    };
    execute!(out, MoveTo(0, 0), Clear(ClearType::All))?;
    Ok(Draws {
        narrow: narrow == Some(true),
        joined: joined == Some(true),
    })
}

#[cfg(test)]
mod tests;
