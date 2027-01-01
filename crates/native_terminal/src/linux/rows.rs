use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::ansi::Rgb;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::prelude::*;

use super::clip::Clip;
use super::surface_tests::{FIRST_DRAW_MAX, STEP_WAIT, Stage, near, pixel, pump_until, run_for};
use super::view::View;
use crate::codec::grid_for;
use crate::event::ViewEvent;
use crate::pane::{Action, GRID_MAX, Pane};
use crate::render::{GPU_FAULT, Shared};
use crate::screen;
use crate::style::{Style, Theme, font_for};

/// The box rows open a view over, in CSS pixels.
pub(super) const ROOM: [f64; 4] = [100.0, 80.0, 480.0, 240.0];

/// The style rows draw with: the app's own font and theme. Input: whether the cursor blinks.
pub(super) fn style(blink: bool) -> Style {
    let (family, source) = font_for("JetBrains Mono").expect("the built-in font");
    Style {
        family,
        source,
        font_px: 13.0,
        blink,
        theme: Theme::default(),
    }
}

/// What the stand-in for the host keeps of its one view, and what it counted.
pub(super) struct State {
    pub(super) view: Option<View>,
    pub(super) pane: Pane,
    pub(super) shared: HashMap<u32, Shared>,
    pub(super) style: Style,
    pub(super) clip: Rc<Clip>,
    place: ([f64; 4], bool),
    scale: u32,
    asked: (u16, u16),
    /// The sizes the program was told, in order.
    pub(super) sizes: Vec<(u16, u16)>,
    /// What was typed for the program, and when the first of it came.
    pub(super) typed: (Vec<u8>, Option<Instant>),
    /// The times the view asked to be looked at.
    pub(super) wakes: u32,
    /// Every event the view told, in order.
    pub(super) heard: Vec<String>,
    /// For each copy the view asked for, what the pane answered and whether the board took it.
    pub(super) copies: Vec<(Result<String, &'static str>, bool)>,
    /// When each frame was handed to the system, and how long it held GTK's thread.
    pub(super) frames: Vec<(Instant, Duration)>,
    /// The code the view ended with.
    pub(super) ended: Option<&'static str>,
}

/// What stands in for the host. It hears a view, lays it out and draws it in the order the host
/// of every system does: an event waits until the call at work is done, then all that changed is
/// drawn once.
pub(super) struct Desk {
    state: RefCell<State>,
    outbox: RefCell<Vec<ViewEvent>>,
}

/// The renderer of a scale key, made when it is first asked for.
fn renderer<'a>(
    held: &'a mut HashMap<u32, Shared>,
    key: u32,
    style: &Style,
) -> Result<&'a mut Shared, &'static str> {
    if let std::collections::hash_map::Entry::Vacant(free) = held.entry(key) {
        free.insert(Shared::new(key as f32 / 100.0, style)?);
    }
    Ok(held.get_mut(&key).expect("a renderer was made"))
}

impl Desk {
    /// Opens a view on a stage as the host does, and has its program attach. Inputs: the stage,
    /// the style and the box. Output: the desk, or the code the view was refused with.
    pub(super) fn open(
        stage: &Stage,
        style: Style,
        css: [f64; 4],
    ) -> Result<Rc<Desk>, &'static str> {
        Desk::open_over(stage, style, css, Clip::new())
    }

    /// Opens a view as `open` does, over boards of the row's own choice. Inputs: as `open` takes
    /// them, and the boards. Output: as `open` gives.
    pub(super) fn open_over(
        stage: &Stage,
        style: Style,
        css: [f64; 4],
        clip: Clip,
    ) -> Result<Rc<Desk>, &'static str> {
        let mut pane = Pane::new(true);
        assert!(pane.on_attached(20, 5));
        let desk = Rc::new(Desk {
            state: RefCell::new(State {
                view: None,
                pane,
                shared: HashMap::new(),
                style,
                clip: Rc::new(clip),
                place: (css, false),
                scale: 0,
                asked: (20, 5),
                sizes: Vec::new(),
                typed: (Vec::new(), None),
                wakes: 0,
                heard: Vec::new(),
                copies: Vec::new(),
                frames: Vec::new(),
                ended: None,
            }),
            outbox: RefCell::default(),
        });
        desk.view(stage)?;
        Ok(desk)
    }

    /// Opens the desk's view, or a new one after the last ended. Input: the stage. Output: ok, or
    /// the code it was refused with.
    pub(super) fn view(self: &Rc<Self>, stage: &Stage) -> Result<(), &'static str> {
        let desk = Rc::downgrade(self);
        self.with(|state| {
            let State {
                shared,
                style,
                clip,
                ..
            } = state;
            let view = View::open(
                &stage.window,
                stage.page.upcast_ref(),
                Rc::clone(clip),
                move |event| Desk::hear(&desk, event),
                |key| renderer(shared, key, style),
            )?;
            view.blink(state.style.blink);
            let adapter = shared[&view.key()].adapter().expect("an adapter");
            eprintln!("{}: {:?} draws with {adapter}", stage.row, stage.system);
            state.ended = None;
            state.scale = view.key();
            state.view = Some(view);
            state.layout();
            Ok(())
        })
    }

    fn hear(desk: &Weak<Desk>, event: ViewEvent) {
        if let Some(desk) = desk.upgrade() {
            desk.outbox.borrow_mut().push(event);
            if let Ok(mut state) = desk.state.try_borrow_mut() {
                desk.settle(&mut state);
            }
        }
    }

    /// Runs work on the view's state, then hears what came meanwhile and draws what changed.
    /// Input: the work. Output: its answer.
    pub(super) fn with<T>(&self, work: impl FnOnce(&mut State) -> T) -> T {
        let mut state = self.state.borrow_mut();
        let answer = work(&mut state);
        self.settle(&mut state);
        answer
    }

    /// Reads the view's state and changes nothing. Input: the question. Output: its answer.
    pub(super) fn ask<T>(&self, question: impl FnOnce(&State) -> T) -> T {
        question(&self.state.borrow())
    }

    fn settle(&self, state: &mut State) {
        loop {
            let events = self.outbox.take();
            if events.is_empty() {
                return state.draw();
            }
            events.into_iter().for_each(|event| state.hear(event));
        }
    }

    /// Prints what the program does, as one turn of the host does. Input: the output.
    pub(super) fn prints(&self, output: &[u8]) {
        self.with(|state| {
            assert!(state.pane.on_output(output));
            state.heed();
        });
    }

    /// Places the view as the page's own call does. Inputs: the box and whether something of the
    /// page covers it.
    pub(super) fn place(&self, css: [f64; 4], covered: bool) {
        self.with(|state| {
            state.place = (css, covered);
            state.layout();
        });
    }

    /// Waits until the view has drawn all its pane holds.
    pub(super) fn drawn(&self) {
        pump_until("newest frame drawn", || self.ask(|state| !state.pane.dirty));
    }

    /// Waits for a quiet view, then starts the counts of frames and wakes again.
    pub(super) fn rest(&self) {
        self.drawn();
        run_for(Duration::from_millis(300));
        self.with(|state| {
            state.frames.clear();
            state.wakes = 0;
        });
    }

    /// What was counted since the last `rest`. Output: the frames and the wakes.
    pub(super) fn counts(&self) -> (usize, u32) {
        self.ask(|state| (state.frames.len(), state.wakes))
    }

    /// One cell in logical pixels. Output: its width and height.
    pub(super) fn cell(&self) -> (f64, f64) {
        self.ask(|state| state.shared[&state.scale].cell_points())
    }

    /// Takes the view away. Output: it, for the row to drop.
    pub(super) fn close(&self) -> Option<View> {
        self.state.borrow_mut().view.take()
    }
}

impl State {
    fn heed(&mut self) {
        if let Some(view) = self.view.as_ref() {
            view.heed(&self.pane);
        }
    }

    fn hear(&mut self, event: ViewEvent) {
        self.heard.push(format!("{event:?}"));
        match event {
            ViewEvent::Key(input) => {
                let bytes = match self.pane.apply(input) {
                    Action::Input { bytes, .. } => bytes,
                    Action::Paste { text } => self.pane.paste_bytes(&text),
                    Action::Local | Action::Nothing => return,
                };
                self.typed.0.extend(bytes);
                self.typed.1.get_or_insert_with(Instant::now);
            }
            ViewEvent::Copy => {
                let answer = self.pane.copy(false);
                let written = answer.as_ref().is_ok_and(|text| self.clip.write(text));
                self.copies.push((answer, written));
                return;
            }
            ViewEvent::Focus(_) => self.pane.dirty = true,
            ViewEvent::Mouse { .. } | ViewEvent::Selected => return,
            ViewEvent::Marked => {
                self.wakes += 1;
                self.pane.dirty = true;
            }
            other => panic!("no row sends {other:?}"),
        }
        self.heed();
    }

    /// Ends the view as the host does, with the code the page shows.
    fn end(&mut self, code: &'static str) {
        self.view = None;
        self.ended = Some(code);
    }

    fn layout(&mut self) {
        let Some(view) = self.view.as_ref() else {
            return;
        };
        let (css, covered) = self.place;
        let shown = self.pane.ready() && !covered && css[2] >= 1.0 && css[3] >= 1.0;
        let placed = view.place(shown.then_some(css));
        if !shown || placed.is_err() {
            assert!(!view.shown());
            return;
        }
        self.scale = view.key();
        let shared = renderer(&mut self.shared, self.scale, &self.style).expect("a renderer");
        let fitted = view.fit(shared);
        let grid = grid_for(css[2], css[3], shared.cell_points(), GRID_MAX);
        let _ = self.pane.resize(grid);
        let size = (grid.0 as u16, grid.1 as u16);
        if size != self.asked {
            self.asked = size;
            self.sizes.push(size);
        }
        self.pane.dirty = true;
        if fitted.is_err() {
            return self.end(GPU_FAULT);
        }
        assert!(view.shown(), "a view laid out to show says that it does");
    }

    fn draw(&mut self) {
        let Some(view) = self.view.as_ref() else {
            return;
        };
        if view.shown() && view.key() != self.scale {
            self.layout();
        }
        let Some(view) = self.view.as_ref() else {
            return;
        };
        if !self.pane.dirty || !view.shown() || !view.ready() {
            return;
        }
        let shared = self.shared.get_mut(&self.scale).expect("a renderer");
        let term = self.pane.term().expect("an attached pane");
        let marked = view.marked();
        let frame = screen::frame(term, &self.style.theme, view.lit(), marked.as_deref());
        let asked = Instant::now();
        let painted = view.paint(shared, &frame);
        let took = asked.elapsed();
        assert!(took < FIRST_DRAW_MAX, "a draw held GTK for {took:?}");
        match painted {
            Ok(()) => {
                self.pane.drew();
                self.frames.push((Instant::now(), took));
            }
            Err(GPU_FAULT) => self.end(GPU_FAULT),
            Err(_) => {}
        }
    }
}

/// A picture of the screen, asked about by the cells of a view.
pub(super) struct Look {
    shot: Pixbuf,
    ratio: f64,
    corner: (f64, f64),
    cell: (f64, f64),
}

impl Look {
    /// The colour at a part of a cell. Inputs: the cell, its column and row, and the part of its
    /// width and height. Output: the colour, or none off the screen.
    pub(super) fn at(&self, cell: (usize, usize), part: (f64, f64)) -> Option<Rgb> {
        let x = self.corner.0 + (cell.0 as f64 + part.0) * self.cell.0;
        let y = self.corner.1 + (cell.1 as f64 + part.1) * self.cell.1;
        pixel(&self.shot, self.ratio, (x as i32, y as i32))
    }

    /// How many points of some cells a colour passes a question at. Inputs: the first cell, how
    /// many follow it in its row, and the question. Output: the count, of 8 by 16 points a cell.
    pub(super) fn count(
        &self,
        cell: (usize, usize),
        wide: usize,
        ask: impl Fn(Rgb) -> bool,
    ) -> usize {
        let across = (0..wide * 8).map(|step| (step / 8, (step % 8) as f64 / 8.0 + 0.05));
        across
            .flat_map(|(next, x)| (0..16).map(move |down| (next, x, f64::from(down) / 16.0 + 0.03)))
            .filter_map(|(next, x, y)| self.at((cell.0 + next, cell.1), (x, y)))
            .filter(|color| ask(*color))
            .count()
    }

    /// What is wrong with a point, when its colour is not the one asked for. Inputs: what the
    /// point is, the cell, the part of it and the colour.
    pub(super) fn wrong(
        &self,
        what: &str,
        cell: (usize, usize),
        part: (f64, f64),
        color: Rgb,
    ) -> Option<String> {
        let seen = self.at(cell, part);
        (!near(color, seen)).then(|| format!("{what}: {seen:?} and not {color:?}"))
    }
}

/// Takes pictures of a desk's view as `pictures` does. Inputs: the stage, the desk, the view's
/// box, the step and what is wrong with a picture.
pub(super) fn looks(
    stage: &Stage,
    desk: &Desk,
    css: [f64; 4],
    step: &str,
    wrong: impl Fn(&Look) -> Vec<String>,
) {
    pictures(stage, || desk.cell(), css, step, wrong);
}

/// Takes pictures of a view until nothing is wrong with one, which stays in the row's folder.
/// Inputs: the stage, what gives the size of one cell now, the view's box, the step and what is
/// wrong with a picture.
pub(super) fn pictures(
    stage: &Stage,
    cell: impl Fn() -> (f64, f64),
    css: [f64; 4],
    step: &str,
    wrong: impl Fn(&Look) -> Vec<String>,
) {
    let file = stage.file(step);
    let started = Instant::now();
    loop {
        run_for(Duration::from_millis(60));
        let (shot, ratio) = stage.shot(&file);
        let look = Look {
            shot,
            ratio,
            corner: (css[0], css[1]),
            cell: cell(),
        };
        let found = wrong(&look);
        if found.is_empty() {
            return;
        }
        assert!(
            started.elapsed() < STEP_WAIT,
            "{} {step}: {found:?}",
            stage.row
        );
    }
}
