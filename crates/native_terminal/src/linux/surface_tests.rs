use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use alacritty_terminal::vte::ansi::Rgb;
use gtk::gdk;
use gtk::gdk_pixbuf::Pixbuf;
use gtk::glib::translate::ToGlibPtr;
use gtk::glib::{self, ControlFlow, Propagation};
use gtk::prelude::*;
use x11_dl::{xlib, xtest};

use super::place::key;
use super::surface::{Child, SKIPPED, UNAVAILABLE};
use crate::render::Shared;
use crate::screen::Frame;
use crate::style::{Style, Theme, font_for};

/// Names the display system these rows run under: x11, weston, sway or broadway. Unset, they
/// do nothing; set, a row with no such display fails.
const DISPLAY: &str = "NATIVE_TERMINAL_DISPLAY";

/// The whole scale that system was started at, 1 when unset.
const SCALE: &str = "NATIVE_TERMINAL_SCALE";

/// The folder each row leaves its last look at the screen in, one picture a step.
const SHOTS: &str = "NATIVE_TERMINAL_SHOTS";

/// Set in the copy of this program that a row starts with no GPU driver.
const NO_GPU: &str = "NATIVE_TERMINAL_NO_GPU";

pub(super) const STEP_WAIT: Duration = Duration::from_secs(20);

/// The longest one draw may hold GTK's thread: a software driver on a loaded machine stays far
/// under it, and a present that waits for a frame nobody takes goes far past it.
pub(super) const DRAW_MAX: Duration = Duration::from_millis(900);

/// The longest a renderer's first draw may take, in which a software driver builds its shaders.
pub(super) const FIRST_DRAW_MAX: Duration = Duration::from_secs(8);

pub(super) const WHITE: Rgb = Rgb {
    r: 255,
    g: 255,
    b: 255,
};
const BLUE: Rgb = Rgb { r: 0, g: 0, b: 255 };
const GREEN: Rgb = Rgb { r: 0, g: 255, b: 0 };
const RED: Rgb = Rgb { r: 255, g: 0, b: 0 };

/// The child's first box in the page, in CSS pixels.
pub(super) const BOX: [f64; 4] = [100.0, 80.0, 200.0, 120.0];

/// The height of the bar that takes the page's bottom away.
const BAR: i32 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum System {
    X11,
    Weston,
    Sway,
    Broadway,
}

/// The system the environment names. Output: it, or none when unset.
pub(super) fn named() -> Option<System> {
    let name = std::env::var(DISPLAY).ok()?;
    Some(match name.as_str() {
        "x11" => System::X11,
        "weston" => System::Weston,
        "sway" => System::Sway,
        "broadway" => System::Broadway,
        other => panic!("{DISPLAY} names no system: {other}"),
    })
}

/// Runs GTK's loop until a condition holds. Inputs: what is awaited and the condition.
pub(super) fn pump_until(what: &str, mut done: impl FnMut() -> bool) {
    let tick = glib::timeout_add_local(Duration::from_millis(4), || ControlFlow::Continue);
    let end = Instant::now() + STEP_WAIT;
    let mut met = done();
    while !met && Instant::now() < end {
        gtk::main_iteration_do(true);
        met = done();
    }
    tick.remove();
    assert!(met, "no {what} in {STEP_WAIT:?}");
}

pub(super) fn run_for(time: Duration) {
    let end = Instant::now() + time;
    pump_until("end of a wait", || Instant::now() >= end);
}

/// Runs a tool to its end while GTK goes on. Input: the command.
pub(super) fn run(command: &mut Command) {
    let name = format!("{command:?}");
    let started = command.stdin(Stdio::null()).spawn();
    let mut tool = started.unwrap_or_else(|error| panic!("{name}: {error}"));
    let mut status = None;
    pump_until(&name, || {
        status = tool.try_wait().expect("a tool's end");
        status.is_some()
    });
    assert!(
        status.is_some_and(|end| end.success()),
        "{name}: {status:?}"
    );
}

pub(super) fn swaymsg(words: &[&str]) {
    run(Command::new("swaymsg").args(words).stdout(Stdio::null()));
}

fn style(color: Rgb) -> Style {
    let (family, source) = font_for("JetBrains Mono").expect("the built-in font");
    Style {
        family,
        source,
        font_px: 13.0,
        blink: false,
        theme: Theme {
            background: color,
            ..Theme::default()
        },
    }
}

fn painted(color: Rgb) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.connect_draw(move |_, context| {
        let part = |channel: u8| f64::from(channel) / 255.0;
        context.set_source_rgb(part(color.r), part(color.g), part(color.b));
        context.paint().expect("a painted widget");
        Propagation::Proceed
    });
    area
}

/// A window that fills the screen, white where its page is, with a bar at its bottom that is
/// blue and hidden at first, and what stands in for the host: it draws the child whenever that
/// owes a frame.
pub(super) struct Stage {
    pub(super) row: &'static str,
    pub(super) system: System,
    pub(super) window: gtk::Window,
    pub(super) page: gtk::DrawingArea,
    bar: gtk::DrawingArea,
    child: Option<Child>,
    shared: Shared,
    key: u32,
    color: Rgb,
    wakes: Rc<Cell<u32>>,
    draws: Vec<Duration>,
    drawn: bool,
    pub(super) output: &'static str,
}

impl Stage {
    /// Sets a stage for a row. Inputs: the row and the systems it runs under. Output: the
    /// stage, or none when the environment names none of them. A named system with no display
    /// fails the row.
    pub(super) fn set(row: &'static str, under: &[System]) -> Option<Stage> {
        let Some(system) = named().filter(|system| under.contains(system)) else {
            eprintln!("{row}: {DISPLAY} names none of {under:?}, so nothing was shown");
            return None;
        };
        gtk::init().expect("the display the environment names");
        let display = gdk::Display::default().expect("a display");
        let kind = match system {
            System::X11 => "GdkX11Display",
            System::Weston | System::Sway => "GdkWaylandDisplay",
            System::Broadway => "GdkBroadwayDisplay",
        };
        assert_eq!(display.type_().name(), kind, "GTK is on {system:?}");
        for domain in ["GLib-GObject", "GLib", "Gdk", "Gtk"] {
            let levels = glib::LogLevels::LEVEL_CRITICAL;
            glib::log_set_handler(Some(domain), levels, false, false, |domain, _, text| {
                panic!("{domain:?} critical: {text}");
            });
        }
        let window = gtk::Window::new(gtk::WindowType::Toplevel);
        window.set_decorated(false);
        window.set_default_size(1280, 800);
        let (page, bar) = (painted(WHITE), painted(BLUE));
        bar.set_size_request(-1, BAR);
        bar.set_no_show_all(true);
        let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
        column.pack_start(&page, true, true, 0);
        column.pack_start(&bar, false, false, 0);
        window.add(&column);
        if system == System::Weston {
            window.fullscreen();
        }
        window.show_all();
        let shared = Shared::new(1.0, &style(GREEN)).expect("a renderer");
        let stage = Stage {
            row,
            system,
            window,
            page,
            bar,
            child: None,
            shared,
            key: 100,
            color: GREEN,
            wakes: Rc::new(Cell::new(0)),
            draws: Vec::new(),
            drawn: false,
            output: "HEADLESS-1",
        };
        pump_until("window on screen", || {
            stage.window.window().is_some_and(|over| over.is_viewable())
                && stage.page.allocated_width() > 300
        });
        run_for(Duration::from_millis(500));
        Some(stage)
    }

    fn make(&self, css: [f64; 4]) -> Result<Child, &'static str> {
        let wakes = Rc::clone(&self.wakes);
        let wake = move || wakes.set(wakes.get() + 1);
        Child::new(&self.window, self.page.upcast_ref(), css, wake)
    }

    fn child(&self) -> &Child {
        self.child.as_ref().expect("a child on the stage")
    }

    /// Draws the child when it owes a frame, with the renderer of its scale.
    fn host(&mut self) {
        let Some(child) = self.child.as_ref() else {
            return;
        };
        if !child.ready() {
            return;
        }
        if child.key() != self.key {
            self.key = child.key();
            let scale = self.key as f32 / 100.0;
            self.shared = Shared::new(scale, &style(self.color)).expect("a renderer");
            self.drawn = false;
        }
        child.fit(&mut self.shared).expect("a fitted surface");
        if !self.drawn {
            let adapter = self.shared.adapter().expect("an adapter");
            eprintln!("{}: {:?} draws with {adapter}", self.row, self.system);
        }
        let fitted = Instant::now();
        let frame = Frame {
            rows: Vec::new(),
            keys: Vec::new(),
            fills: Vec::new(),
            cursor: None,
            preedit: None,
        };
        let drawn = child.draw(&mut self.shared, &frame);
        let took = fitted.elapsed();
        let most = if self.drawn { DRAW_MAX } else { FIRST_DRAW_MAX };
        assert!(took < most, "{}: a draw held GTK for {took:?}", self.row);
        match drawn {
            Ok(()) => {
                self.draws.push(took);
                self.drawn = true;
            }
            Err(code) => assert_eq!(code, SKIPPED, "{}", self.row),
        }
    }

    /// Gives the child a new colour to draw in. Input: the colour.
    fn paint(&mut self, color: Rgb) {
        self.color = color;
        self.shared.set_style(&style(color)).expect("a style");
        self.child().changed();
    }

    /// Runs the host and GTK for a while. Input: how long.
    fn host_for(&mut self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end {
            self.host();
            run_for(Duration::from_millis(5));
        }
    }

    /// A picture of the whole screen and how many of its pixels a logical one takes. Input: the
    /// file it is left in.
    pub(super) fn shot(&self, file: &Path) -> (Pixbuf, f64) {
        match self.system {
            System::X11 => {
                let root = gdk::Screen::default()
                    .and_then(|screen| screen.root_window())
                    .expect("a root window");
                let (width, height) = (root.width(), root.height());
                let shot = root.pixbuf(0, 0, width, height).expect("the screen");
                shot.savev(file, "png", &[]).expect("a saved picture");
                let ratio = f64::from(shot.width()) / f64::from(width);
                return (shot, ratio);
            }
            System::Sway => run(Command::new("grim").args(["-o", self.output]).arg(file)),
            System::Weston => {
                let folder = tempfile::tempdir().expect("a folder");
                run(Command::new("weston-screenshooter").current_dir(folder.path()));
                let mut made = std::fs::read_dir(folder.path()).expect("the folder");
                let made = made.next().expect("a picture").expect("a picture").path();
                std::fs::copy(made, file).expect("a kept picture");
            }
            System::Broadway => panic!("broadway shows no screen"),
        }
        let shot = Pixbuf::from_file(file).expect("a picture of the screen");
        let ratio = f64::from(shot.width()) / f64::from(self.window.allocated_width());
        (shot, ratio)
    }

    /// The file a step of the row leaves its picture in. Input: the step.
    pub(super) fn file(&self, step: &str) -> PathBuf {
        let folder = std::env::var_os(SHOTS).map_or_else(std::env::temp_dir, PathBuf::from);
        std::fs::create_dir_all(&folder).expect("the folder of pictures");
        folder.join(format!("{}-{step}.png", self.row))
    }

    /// Hosts the child until the screen shows the colours asked for, or fails with the ones it
    /// shows. Inputs: the step and points of the window, in logical pixels, with their colour.
    fn shows(&mut self, step: &str, points: &[(i32, i32, Rgb)]) {
        let file = self.file(step);
        let end = Instant::now() + STEP_WAIT;
        loop {
            self.host_for(Duration::from_millis(60));
            let (shot, ratio) = self.shot(&file);
            let wrong: Vec<_> = points
                .iter()
                .map(|(x, y, color)| (*x, *y, *color, pixel(&shot, ratio, (*x, *y))))
                .filter(|(_, _, color, seen)| !near(*color, *seen))
                .collect();
            if wrong.is_empty() {
                return;
            }
            assert!(
                Instant::now() < end,
                "{} {step}: x, y, the colour asked for and the one seen: {wrong:?}",
                self.row
            );
        }
    }

    /// The points that say a child fills a box and the page shows right beside it. Inputs: the
    /// box in logical pixels and the child's colour. Output: the points.
    fn around(css: [f64; 4], color: Rgb) -> Vec<(i32, i32, Rgb)> {
        let [x, y, w, h] = css.map(|edge| edge as i32);
        let (right, bottom) = (x + w, y + h);
        let (across, down) = (x + w / 2, y + h / 2);
        vec![
            (across, down, color),
            (x + 3, y + 3, color),
            (right - 4, bottom - 4, color),
            (x - 4, down, WHITE),
            (right + 3, down, WHITE),
            (across, y - 4, WHITE),
            (across, bottom + 3, WHITE),
        ]
    }

    /// Shows a new child over a box and checks it on the screen. Input: the box.
    fn open(&mut self, css: [f64; 4]) {
        let child = self.make(css).expect("a child");
        assert!(!child.shown() && !child.ready(), "a child is made hidden");
        child.show(true);
        self.child = Some(child);
        self.shows("placed", &Stage::around(css, GREEN));
    }

    /// Ends a row: its child goes and only the page is left, when the window still shows, and
    /// the times its draws took are printed.
    fn strike(mut self) {
        let shown = self.child.take().is_some_and(|child| child.shown());
        if shown {
            self.shows("struck", &[(200, 140, WHITE)]);
        }
        self.draws.sort_unstable();
        let at = |part: usize| {
            self.draws
                .get((self.draws.len() * part / 100).saturating_sub(1))
        };
        eprintln!(
            "{}: {} draws, half under {:?}, 95 of 100 under {:?}, longest {:?}",
            self.row,
            self.draws.len(),
            at(50),
            at(95),
            self.draws.last()
        );
        run_for(Duration::from_millis(50));
    }
}

impl Drop for Stage {
    /// Ends what the host holds, however the row ends, so a row that fails shows its own words.
    fn drop(&mut self) {
        crate::host::trial_end();
    }
}

pub(super) fn pixel(shot: &Pixbuf, ratio: f64, at: (i32, i32)) -> Option<Rgb> {
    let device = |logical: i32| ((f64::from(logical) + 0.5) * ratio) as i32;
    let (x, y) = (device(at.0), device(at.1));
    if x >= shot.width() || y >= shot.height() {
        return None;
    }
    let first = usize::try_from(y * shot.rowstride() + x * shot.n_channels()).ok()?;
    let bytes = shot.read_pixel_bytes();
    let channels = bytes.get(first..first + 3)?;
    Some(Rgb {
        r: channels[0],
        g: channels[1],
        b: channels[2],
    })
}

pub(super) fn near(asked: Rgb, seen: Option<Rgb>) -> bool {
    seen.is_some_and(|seen| {
        asked.r.abs_diff(seen.r) < 9 && asked.g.abs_diff(seen.g) < 9 && asked.b.abs_diff(seen.b) < 9
    })
}

pub(super) const SCREENS: [System; 3] = [System::X11, System::Weston, System::Sway];

#[test]
fn a_placed_child_shows_its_pixels_and_the_page_shows_beside_it() {
    let row = "a_placed_child_shows_its_pixels_and_the_page_shows_beside_it";
    let Some(mut stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let scale = std::env::var(SCALE).map_or(1, |text| text.parse().expect("a whole scale"));
    stage.open(BOX);
    assert_eq!(stage.child().key(), key(scale));
    let side = scale.unsigned_abs();
    assert_eq!(stage.child().size(), (200 * side, 120 * side));
    stage.strike();
}

#[test]
fn a_child_moves_resizes_hides_and_shows_again() {
    let row = "a_child_moves_resizes_hides_and_shows_again";
    let Some(mut stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    stage.open(BOX);
    let moved = [220.0, 150.0, 300.0, 60.0];
    stage.child().place(moved).expect("a place");
    let mut points = Stage::around(moved, GREEN);
    points.push((110, 90, WHITE));
    stage.shows("moved", &points);
    let refused = stage.child().place([0.0, 0.0, f64::NAN, 1.0]);
    assert_eq!(refused, Err("native_terminal_rect_invalid"));
    stage.shows("refused", &points);

    stage.child().show(false);
    stage.shows("hidden", &[(300, 180, WHITE), (230, 160, WHITE)]);
    stage.child().changed();
    let drawn = stage.draws.len();
    stage.host_for(Duration::from_millis(300));
    assert!(!stage.child().shown() && !stage.child().ready());
    assert_eq!(stage.draws.len(), drawn, "a hidden child never draws");

    stage.child().place(BOX).expect("a place");
    stage.paint(RED);
    stage.child().show(true);
    stage.shows("shown", &Stage::around(BOX, RED));
    stage.strike();
}

#[test]
fn a_child_shows_only_inside_the_page_and_follows_its_size() {
    let row = "a_child_shows_only_inside_the_page_and_follows_its_size";
    let Some(mut stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    let height = stage.page.allocated_height();
    let low = [
        100.0,
        f64::from(height - 2 * BAR),
        200.0,
        1.5 * f64::from(BAR),
    ];
    stage.open(low);
    let (inside, under) = (height - BAR - 4, height - BAR + 4);
    stage.bar.show();
    stage.shows(
        "cut",
        &[
            (200, inside, GREEN),
            (200, under, BLUE),
            (110, height - 4, BLUE),
            (96, inside, WHITE),
        ],
    );
    stage.bar.hide();
    stage.shows("whole", &Stage::around(low, GREEN));

    let beyond = [-50.0, -20.0, 120.0, 90.0];
    stage.child().place(beyond).expect("a place");
    stage.shows(
        "beyond",
        &[
            (4, 4, GREEN),
            (66, 66, GREEN),
            (74, 30, WHITE),
            (30, 74, WHITE),
        ],
    );
    let outside = [12_000.0, 0.0, 200.0, 90.0];
    stage.child().place(outside).expect("a place");
    stage.shows("outside", &[(4, 4, WHITE), (66, 66, WHITE)]);
    assert!(!stage.child().shown() && !stage.child().ready());
    stage.child().place(BOX).expect("a place");
    stage.shows("back", &Stage::around(BOX, GREEN));
    stage.strike();
}

#[test]
fn a_window_hidden_and_shown_again_has_its_child_back() {
    let row = "a_window_hidden_and_shown_again_has_its_child_back";
    let Some(mut stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    stage.open(BOX);
    for round in ["first", "second"] {
        stage.window.hide();
        stage.child().changed();
        let drawn = stage.draws.len();
        stage.host_for(Duration::from_millis(300));
        assert!(!stage.child().shown() && !stage.child().ready());
        assert_eq!(
            stage.draws.len(),
            drawn,
            "no draw while the window is hidden"
        );
        stage.wakes.set(0);
        stage.window.show();
        pump_until("wake of the child's owner", || stage.wakes.get() > 0);
        stage.shows(round, &Stage::around(BOX, GREEN));
    }
    stage.strike();
}

#[test]
fn a_window_closed_before_its_child_leaves_it_with_nothing_to_draw() {
    let row = "a_window_closed_before_its_child_leaves_it_with_nothing_to_draw";
    let Some(mut stage) = Stage::set(row, &SCREENS) else {
        return;
    };
    stage.open(BOX);
    // SAFETY: nothing of the row uses the window's widgets after this but through GTK, which
    // refuses a destroyed one.
    unsafe { stage.window.destroy() };
    let child = stage.child.take().expect("a child");
    child.changed();
    assert!(!child.shown() && !child.ready());
    assert_eq!(child.fit(&mut stage.shared), Err(UNAVAILABLE));
    assert_eq!(child.place(BOX), Ok(()));
    child.show(false);
    child.show(true);
    run_for(Duration::from_millis(200));
    drop(child);
    gdk::Display::default().expect("a display").sync();
    run_for(Duration::from_millis(100));
}

/// Starts a page's change of scale on X11, which has one scale for its whole display.
pub(super) fn rescale_x11(scale: i32) {
    let display = gdk::Display::default().expect("a display");
    let display = display
        .downcast::<gdkx11::X11Display>()
        .expect("an X11 display");
    // SAFETY: `display` is a live X11 display object for the length of the call.
    unsafe { gdkx11::ffi::gdk_x11_display_set_window_scale(display.to_glib_none().0, scale) };
}

#[test]
fn a_child_keeps_its_place_on_the_page_at_every_scale_and_screen() {
    let row = "a_child_keeps_its_place_on_the_page_at_every_scale_and_screen";
    let Some(mut stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    stage.open(BOX);
    let keyed = |stage: &Stage, key: u32| {
        pump_until("new scale", || stage.child().key() == key);
        pump_until("frame owed at the new scale", || stage.child().ready());
    };
    if stage.system == System::X11 {
        rescale_x11(2);
        keyed(&stage, 200);
        assert_eq!(stage.child().size(), (400, 240));
        stage.shows("twice", &Stage::around(BOX, GREEN));
        rescale_x11(1);
        keyed(&stage, 100);
        stage.shows("once", &Stage::around(BOX, GREEN));
        return stage.strike();
    }
    swaymsg(&["output", "HEADLESS-1", "scale", "2"]);
    keyed(&stage, 200);
    assert_eq!(stage.child().size(), (400, 240));
    stage.shows("twice", &Stage::around(BOX, GREEN));
    swaymsg(&["output", "HEADLESS-1", "scale", "1.5"]);
    pump_until("window at the new scale", || {
        (850..=856).contains(&stage.window.allocated_width())
    });
    stage.shows("one-and-a-half", &Stage::around(BOX, GREEN));
    swaymsg(&["create_output"]);
    swaymsg(&[
        "output",
        "HEADLESS-2",
        "resolution",
        "1280x800",
        "scale",
        "1",
    ]);
    swaymsg(&["move", "container", "to", "output", "HEADLESS-2"]);
    stage.output = "HEADLESS-2";
    keyed(&stage, 100);
    stage.paint(RED);
    stage.shows("other-screen", &Stage::around(BOX, RED));
    stage.strike();
}

#[test]
fn a_child_uncovered_by_another_window_is_drawn_again() {
    let row = "a_child_uncovered_by_another_window_is_drawn_again";
    let Some(mut stage) = Stage::set(row, &[System::X11]) else {
        return;
    };
    stage.open(BOX);
    let cover = gtk::Window::new(gtk::WindowType::Popup);
    cover.add(&painted(BLUE));
    cover.set_default_size(300, 300);
    cover.move_(50, 50);
    cover.show_all();
    stage.shows("covered", &[(200, 140, BLUE)]);
    stage.wakes.set(0);
    cover.hide();
    pump_until("wake of the child's owner", || stage.wakes.get() > 0);
    stage.shows("uncovered", &Stage::around(BOX, GREEN));
    stage.strike();
}

/// Presses and lets go of the left button at a point of the screen and then of the A key, as
/// the server's own test extension does for a real mouse and keyboard. Input: the point.
fn press_x11(at: (i32, i32)) {
    let display = gdk::Display::default().expect("a display");
    let gdk = display
        .downcast::<gdkx11::X11Display>()
        .expect("an X11 display");
    let xlib = xlib::Xlib::open().expect("libX11");
    let test = xtest::Xf86vmode::open().expect("libXtst");
    // SAFETY: `gdk` holds the connection open until the end of the row.
    unsafe {
        let raw = gdkx11::ffi::gdk_x11_display_get_xdisplay(gdk.to_glib_none().0);
        let raw = raw.cast::<xlib::Display>();
        let key = u32::from((xlib.XKeysymToKeycode)(raw, u64::from(b'a')));
        (test.XTestFakeMotionEvent)(raw, -1, at.0, at.1, 0);
        for down in [1, 0] {
            (test.XTestFakeButtonEvent)(raw, 1, down, 0);
        }
        for down in [1, 0] {
            (test.XTestFakeKeyEvent)(raw, key, down, 0);
        }
        (xlib.XFlush)(raw);
    }
}

#[test]
fn clicks_and_keys_reach_the_page_beside_the_child_and_under_it() {
    let row = "clicks_and_keys_reach_the_page_beside_the_child_and_under_it";
    let Some(mut stage) = Stage::set(row, &[System::X11, System::Sway]) else {
        return;
    };
    let clicks = Rc::new(Cell::new((0, (0, 0))));
    let keys = Rc::new(Cell::new(0));
    stage.page.add_events(gdk::EventMask::BUTTON_PRESS_MASK);
    let seen = Rc::clone(&clicks);
    stage.page.connect_button_press_event(move |_, event| {
        let (x, y) = event.position();
        seen.set((seen.get().0 + 1, (x as i32, y as i32)));
        Propagation::Stop
    });
    let typed = Rc::clone(&keys);
    stage.window.connect_key_press_event(move |_, event| {
        if event.keyval().to_unicode() == Some('a') {
            typed.set(typed.get() + 1);
        }
        Propagation::Stop
    });
    stage.open(BOX);
    if stage.system == System::Sway {
        eprintln!("{row}: sway has no pointer here, so only the key was tried");
        run(Command::new("wtype").args(["-s", "300", "a"]));
        pump_until("key on the page", || keys.get() == 1);
        return stage.strike();
    }
    for (count, at) in [(1, (400, 300)), (2, (200, 140))] {
        press_x11(at);
        pump_until("click and key on the page", || {
            clicks.get() == (count, at) && keys.get() == count
        });
    }
    stage.strike();
}

#[test]
fn a_window_that_can_hold_no_child_is_refused_in_plain_words() {
    let row = "a_window_that_can_hold_no_child_is_refused_in_plain_words";
    let every = [SCREENS.as_slice(), &[System::Broadway]].concat();
    let Some(stage) = Stage::set(row, &every) else {
        return;
    };
    let wake = || ();
    if stage.system == System::Broadway {
        assert_eq!(stage.make(BOX).err(), Some(UNAVAILABLE), "another display");
        return;
    }
    let hidden = gtk::Window::new(gtk::WindowType::Toplevel);
    let page = gtk::DrawingArea::new();
    hidden.add(&page);
    let refused = |window: &gtk::Window, page: &gtk::DrawingArea| {
        Child::new(window, page.upcast_ref(), BOX, wake).err()
    };
    assert_eq!(refused(&hidden, &page), Some(UNAVAILABLE), "never shown");
    assert_eq!(
        refused(&stage.window, &page),
        Some(UNAVAILABLE),
        "another window's page"
    );
    let bad = stage.make([0.0, 0.0, 0.0, 10.0]).err();
    assert_eq!(bad, Some("native_terminal_rect_invalid"));
}

/// This program once more, to run one row in. Input: the row, by its whole path. Output: the
/// command.
pub(super) fn again(row: &str) -> Command {
    let program = std::env::current_exe().expect("this program");
    let mut command = Command::new(program);
    command.args(["--exact", "--nocapture"]);
    command.arg(row);
    command
}

/// Runs a row in a copy of this program that finds no GPU driver, when a screen is named. Input:
/// the row, by its whole path. Output: whether this is that copy, which goes on with the row.
pub(super) fn bare(row: &str) -> bool {
    if std::env::var_os(NO_GPU).is_some() {
        return true;
    }
    if named().is_some_and(|system| SCREENS.contains(&system)) {
        let mut copy = again(row);
        for name in [
            "VK_DRIVER_FILES",
            "VK_ICD_FILENAMES",
            "__EGL_VENDOR_LIBRARY_FILENAMES",
        ] {
            copy.env(name, "/nonexistent/driver.json");
        }
        let end = copy.env(NO_GPU, "1").status().expect("the copy's end");
        assert!(end.success(), "the copy with no driver: {end:?}");
    }
    false
}

#[test]
fn a_computer_with_no_gpu_driver_is_refused_in_plain_words() {
    let row = "a_computer_with_no_gpu_driver_is_refused_in_plain_words";
    if !bare(&format!("linux::surface_tests::{row}")) {
        return;
    }
    let mut stage = Stage::set(row, &SCREENS).expect("a display");
    let child = stage.make(BOX).expect("a child");
    child.show(true);
    let asked = Instant::now();
    assert_eq!(child.fit(&mut stage.shared), Err(UNAVAILABLE));
    let took = asked.elapsed();
    assert!(took < DRAW_MAX, "a refusal held GTK for {took:?}");
    eprintln!("{row}: {:?} refused in {took:?}", stage.system);
    assert!(child.ready(), "its frame is still owed");
    let bytes = Frame {
        rows: Vec::new(),
        keys: Vec::new(),
        fills: Vec::new(),
        cursor: None,
        preedit: None,
    };
    assert_eq!(child.draw(&mut stage.shared, &bytes), Err(UNAVAILABLE));
}

#[test]
fn a_named_display_that_is_not_there_fails_its_row() {
    let row = "a_placed_child_shows_its_pixels_and_the_page_shows_beside_it";
    let mut lost = again(&format!("linux::surface_tests::{row}"));
    lost.env(DISPLAY, "x11").env("GDK_BACKEND", "x11");
    lost.env("DISPLAY", ":4095").env_remove("WAYLAND_DISPLAY");
    let end = lost.output().expect("the copy's end");
    let text = String::from_utf8_lossy(&end.stderr);
    assert!(!end.status.success(), "{text}");
    assert!(text.contains("the display the environment names"), "{text}");
}
