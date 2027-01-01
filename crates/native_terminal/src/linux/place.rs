/// The largest edge of a place on the page, in logical pixels.
pub const RECT_MAX: i32 = 16_384;

/// The plain code for a page rectangle that cannot be placed.
pub const RECT_INVALID: &str = "native_terminal_rect_invalid";

/// The longest side a surface is first asked for, in device pixels, before the GPU has named
/// its own limit: X11 places no window past a signed 16-bit side.
pub const SIDE_FIRST: u32 = 16_384;

/// The largest whole scale of a window that is read; GTK gives whole scales only.
const SCALE_MAX: i32 = 16;

/// The largest scale key the render core draws at, in percent.
const KEY_MAX: u32 = 400;

/// A rectangle in logical pixels: GTK's own, which a page at zoom 1 shares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// The rectangle moved by an offset, such as the page's place in its window. Input: the
    /// offset. Output: the rectangle.
    pub fn moved(self, offset: (i32, i32)) -> Rect {
        Rect {
            x: self.x.saturating_add(offset.0),
            y: self.y.saturating_add(offset.1),
            ..self
        }
    }

    /// The part of the rectangle inside another. Input: the other. Output: the part, or none
    /// when they share no pixel.
    pub fn inside(self, bounds: Rect) -> Option<Rect> {
        let x = self.x.max(bounds.x);
        let y = self.y.max(bounds.y);
        let right = self.x.saturating_add(self.w);
        let bottom = self.y.saturating_add(self.h);
        let w = right
            .min(bounds.x.saturating_add(bounds.w))
            .checked_sub(x)?;
        let h = bottom
            .min(bounds.y.saturating_add(bounds.h))
            .checked_sub(y)?;
        if w < 1 || h < 1 {
            return None;
        }
        assert!(w <= self.w && h <= self.h, "a part is no larger");
        Some(Rect { x, y, w, h })
    }
}

/// The logical rectangle of the page's terminal box. Input: x, y, width and height in CSS
/// pixels. Output: the rectangle, edges rounded so that boxes which touch on the page touch on
/// screen, or `native_terminal_rect_invalid` for a value that is not finite, out of bounds or
/// under a pixel.
pub fn rect(css: [f64; 4]) -> Result<Rect, &'static str> {
    let max = f64::from(RECT_MAX);
    if !css.iter().all(|v| v.is_finite() && v.abs() <= max) {
        return Err(RECT_INVALID);
    }
    let [x, y, w, h] = css;
    let (left, top) = (x.round(), y.round());
    let (width, height) = ((x + w).round() - left, (y + h).round() - top);
    if !(1.0..=max).contains(&width) || !(1.0..=max).contains(&height) {
        return Err(RECT_INVALID);
    }
    Ok(Rect {
        x: left as i32,
        y: top as i32,
        w: width as i32,
        h: height as i32,
    })
}

/// A window's scale held to what is read: 1 to 16. Input: GTK's scale factor. Output: the
/// scale.
pub fn scale(factor: i32) -> i32 {
    factor.clamp(1, SCALE_MAX)
}

/// The scale key the render core draws at for a window's scale. Input: the scale, 1 to 16.
/// Output: the key in percent, 100 to 400.
pub fn key(scale: i32) -> u32 {
    assert!((1..=SCALE_MAX).contains(&scale), "a scale, got {scale}");
    (scale.unsigned_abs() * 100).min(KEY_MAX)
}

/// The size in device pixels a surface over a rectangle is drawn at. Inputs: the rectangle,
/// the window's scale and the longest side the GPU draws. Output: width and height, each at
/// least 1 and held to that side.
pub fn pixels(rect: Rect, scale: i32, side_max: u32) -> (u32, u32) {
    assert!((1..=SCALE_MAX).contains(&scale), "a scale, got {scale}");
    assert!(rect.w >= 1 && rect.h >= 1, "a placed rectangle");
    assert!(
        side_max >= SCALE_MAX.unsigned_abs(),
        "a side of a logical pixel"
    );
    let side = |logical: i32| (logical.unsigned_abs() * scale.unsigned_abs()).min(side_max);
    (side(rect.w), side(rect.h))
}

/// What a surface holds: the size of its picture in device pixels and the scale that was
/// drawn at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer {
    pub size: (u32, u32),
    pub scale: i32,
}

/// Which pixels of a buffer a Wayland surface shows, x, y, width and height in the buffer,
/// and the logical size they fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cut {
    pub source: [i32; 4],
    pub size: (i32, i32),
}

/// Where a Wayland surface sits in its window, and whether over the page or under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub at: (i32, i32),
    pub over: bool,
}

/// A surface's rectangle in its window, the part of it that shows, none while it is off
/// screen, and the page's top left corner, where it waits under the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub rect: Rect,
    pub part: Option<Rect>,
    pub corner: (i32, i32),
}

/// One request to a Wayland compositor. A `Cut` takes hold with the surface's next commit,
/// a `Spot` with its window's, which only GTK commits: `Redraw` has GTK do it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    AskFrame,
    Cut(Cut),
    Spot(Spot),
    Commit,
    Redraw,
}

impl Placed {
    /// What a buffer shows here: its pixels over the part on screen, never one outside the
    /// buffer, which would end the app's connection; off screen, its first pixel under the
    /// page. A surface with no buffer yet only has its spot. Input: the buffer. Output: the
    /// pixels and the spot.
    fn showing(&self, buffer: Option<Buffer>) -> (Option<Cut>, Spot) {
        let held = buffer.map(|buffer| {
            assert!(
                (1..=SCALE_MAX).contains(&buffer.scale),
                "a buffer has a scale"
            );
            let whole = |side: u32| i32::try_from(side).expect("a bounded side") / buffer.scale;
            let (w, h) = (whole(buffer.size.0), whole(buffer.size.1));
            assert!(w >= 1 && h >= 1, "a buffer of at least a logical pixel");
            (buffer.scale, Rect { w, h, ..self.rect })
        });
        let part = match held {
            Some((_, area)) => self.part.and_then(|part| part.inside(area)),
            None => self.part,
        };
        let spot = match part {
            Some(part) => Spot {
                at: (part.x, part.y),
                over: true,
            },
            None => Spot {
                at: self.corner,
                over: false,
            },
        };
        let cut = held.map(|(scale, _)| {
            part.map_or(
                Cut {
                    source: [0, 0, 1, 1],
                    size: (1, 1),
                },
                |part| Cut {
                    source: [
                        (part.x - self.rect.x) * scale,
                        (part.y - self.rect.y) * scale,
                        part.w * scale,
                        part.h * scale,
                    ],
                    size: (part.w, part.h),
                },
            )
        });
        (cut, spot)
    }

    /// The requests that move a surface with the buffer it holds. Input: that buffer, or none
    /// before the first. Output: them, in order.
    pub fn moving(&self, held: Option<Buffer>) -> Vec<Step> {
        let (cut, spot) = self.showing(held);
        match cut {
            Some(cut) => vec![Step::Cut(cut), Step::Spot(spot), Step::Commit, Step::Redraw],
            None => vec![Step::Spot(spot), Step::Redraw],
        }
    }

    /// The requests right before a buffer is presented, whose own commit carries them. Input:
    /// the buffer. Output: them, in order.
    pub fn presenting(&self, next: Buffer) -> Vec<Step> {
        let (cut, spot) = self.showing(Some(next));
        let cut = cut.expect("a buffer has pixels to show");
        vec![Step::AskFrame, Step::Cut(cut), Step::Spot(spot)]
    }

    /// The requests once a buffer was presented: the first one shows only after the window's
    /// next commit, and so does one that moved the surface. Inputs: the buffer held before,
    /// or none, and the one presented. Output: them.
    pub fn presented(&self, before: Option<Buffer>, now: Buffer) -> Vec<Step> {
        let moved = self.showing(before).1 != self.showing(Some(now)).1;
        if before.is_none() || moved {
            vec![Step::Redraw]
        } else {
            Vec::new()
        }
    }
}

/// When a surface may present: on screen, with a change to draw, and not before the system
/// took the last frame, since a present past that waits for a frame a hidden surface may
/// never get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacing {
    hidden: bool,
    clipped: bool,
    waiting: bool,
    dirty: bool,
}

impl Pacing {
    /// A new surface's pacing. Input: whether it is hidden. Output: one that owes its first
    /// frame.
    pub fn new(hidden: bool) -> Pacing {
        Pacing {
            hidden,
            clipped: false,
            waiting: false,
            dirty: true,
        }
    }

    /// The pacing of a surface made anew in the place of a lost one. Output: it, as hidden as
    /// before and owing a frame.
    pub fn anew(self) -> Pacing {
        Pacing {
            clipped: self.clipped,
            ..Pacing::new(self.hidden)
        }
    }

    /// Whether the surface is on screen. Output: the answer.
    pub fn on_screen(&self) -> bool {
        !self.hidden && !self.clipped
    }

    /// Whether the surface is on screen with a frame to draw. Output: the answer.
    pub fn owes(&self) -> bool {
        self.on_screen() && self.dirty
    }

    /// Whether a present may happen now. Output: the answer.
    pub fn ready(&self) -> bool {
        self.owes() && !self.waiting
    }

    /// Whether the last frame has yet to be taken. Output: the answer.
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    /// Notes a change to draw.
    pub fn changed(&mut self) {
        self.dirty = true;
    }

    /// Hides the surface or shows it; a shown one is drawn again. Input: whether it hides.
    pub fn hide(&mut self, hidden: bool) {
        self.dirty |= self.hidden && !hidden;
        self.hidden = hidden;
    }

    /// Notes whether no part of the surface is inside the page; one that comes back is drawn
    /// again. Input: whether none is.
    pub fn clip(&mut self, clipped: bool) {
        self.dirty |= self.clipped && !clipped;
        self.clipped = clipped;
    }

    /// Notes a present about to happen.
    pub fn presenting(&mut self) {
        assert!(self.ready(), "a present only when ready: {self:?}");
        self.dirty = false;
        self.waiting = true;
    }

    /// Notes a present about to happen, which counts only once its attempt is done. Output: the
    /// attempt.
    pub fn attempt(&mut self) -> Attempt<'_> {
        self.presenting();
        Attempt {
            pacing: self,
            done: false,
        }
    }

    /// Notes that the present did not happen: its frame is owed again.
    pub fn not_presented(&mut self) {
        self.waiting = false;
        self.dirty = true;
    }

    /// Notes that the system took the last frame.
    pub fn taken(&mut self) {
        self.waiting = false;
    }
}

/// A present under way. One that ends before it is done, by an error or a panic, leaves its frame
/// owed.
#[must_use]
pub struct Attempt<'a> {
    pacing: &'a mut Pacing,
    done: bool,
}

impl Attempt<'_> {
    /// Notes that the present went out.
    pub fn done(mut self) {
        self.done = true;
    }
}

impl Drop for Attempt<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.pacing.not_presented();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    fn placed(rect: Rect, page: Rect) -> Placed {
        Placed {
            rect,
            part: rect.inside(page),
            corner: (page.x, page.y),
        }
    }

    fn drawn(rect: Rect, scale: i32) -> Buffer {
        Buffer {
            size: pixels(rect, scale, SIDE_FIRST),
            scale,
        }
    }

    #[test]
    fn a_page_box_is_finite_bounded_and_at_least_a_pixel() {
        assert_eq!(rect([10.4, 20.6, 400.0, 240.0]), Ok(at(10, 21, 400, 240)));
        assert_eq!(rect([-3.0, 0.0, 1.0, 1.0]), Ok(at(-3, 0, 1, 1)));
        let past = f64::from(RECT_MAX) + 1.0;
        for bad in [
            [f64::NAN, 0.0, 10.0, 10.0],
            [0.0, f64::INFINITY, 10.0, 10.0],
            [0.0, 0.0, 0.4, 10.0],
            [0.0, 0.0, 10.0, 0.0],
            [0.0, 0.0, -10.0, 10.0],
            [past, 0.0, 10.0, 10.0],
            [0.0, 0.0, past, 10.0],
        ] {
            assert_eq!(rect(bad), Err(RECT_INVALID), "{bad:?}");
        }
    }

    #[test]
    fn boxes_that_touch_on_the_page_touch_on_screen() {
        let left = rect([0.3, 0.0, 100.3, 50.0]).expect("the left box");
        let right = rect([100.6, 0.0, 99.0, 50.0]).expect("the right box");
        assert_eq!(left.x + left.w, right.x);
    }

    #[test]
    fn a_surface_is_as_large_as_its_box_at_the_windows_scale_up_to_the_gpus_side() {
        let rect = at(5, 7, 400, 240);
        assert_eq!(pixels(rect, 1, SIDE_FIRST), (400, 240));
        assert_eq!(pixels(rect, 2, SIDE_FIRST), (800, 480));
        assert_eq!(pixels(rect, 3, 1000), (1000, 720));
        assert_eq!((scale(0), scale(3), scale(99)), (1, 3, SCALE_MAX));
        assert_eq!((key(1), key(3), key(SCALE_MAX)), (100, 300, KEY_MAX));
    }

    #[test]
    fn only_the_part_inside_the_page_shows() {
        let page = at(0, 40, 800, 560);
        let whole = at(100, 120, 400, 240);
        assert_eq!(whole.inside(page), Some(whole));
        assert_eq!(
            at(600, 500, 400, 240).inside(page),
            Some(at(600, 500, 200, 100))
        );
        assert_eq!(at(-50, 0, 400, 240).inside(page), Some(at(0, 40, 350, 200)));
        assert_eq!(at(800, 120, 400, 240).inside(page), None);
        assert_eq!(at(100, -200, 400, 240).inside(page), None);
        assert_eq!(whole.inside(at(0, 40, 0, 0)), None);
        assert_eq!(whole.moved((10, -20)), at(110, 100, 400, 240));
    }

    #[test]
    fn a_surface_is_never_cut_outside_the_buffer_it_holds() {
        let page = at(0, 30, 640, 400);
        let boxes = [
            at(100, 80, 200, 120),
            at(600, 400, 300, 300),
            at(-40, 0, 90, 90),
            at(0, 30, 1, 1),
            at(900, 900, 50, 50),
            at(-100, -100, 16_384, 16_384),
        ];
        for now in boxes {
            for before in boxes {
                for scale in [1, 2, 3, 4, SCALE_MAX] {
                    let buffer = drawn(before, scale);
                    let (cut, spot) = placed(now, page).showing(Some(buffer));
                    let cut = cut.expect("a buffer is cut");
                    let [x, y, w, h] = cut.source;
                    let case = format!("{before:?} at {scale} shown at {now:?}: {cut:?}");
                    assert!(x >= 0 && y >= 0 && w >= 1 && h >= 1, "{case}");
                    assert!((x + w).unsigned_abs() <= buffer.size.0, "{case}");
                    assert!((y + h).unsigned_abs() <= buffer.size.1, "{case}");
                    assert!(cut.size.0 >= 1 && cut.size.1 >= 1, "{case}");
                    if spot.over {
                        let shown = at(spot.at.0, spot.at.1, cut.size.0, cut.size.1);
                        assert_eq!(shown.inside(page), Some(shown), "{case}");
                        assert_eq!((w, h), (cut.size.0 * scale, cut.size.1 * scale), "{case}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_rescaled_surface_keeps_its_place_and_size_while_it_holds_the_old_buffer() {
        let rect = at(100, 80, 200, 120);
        let page = placed(rect, at(0, 0, 640, 400));
        let (old, old_spot) = page.showing(Some(drawn(rect, 1)));
        let (new, new_spot) = page.showing(Some(drawn(rect, 2)));
        let (old, new) = (old.expect("the old cut"), new.expect("the new cut"));
        assert_eq!((old.size, old_spot), (new.size, new_spot));
        assert_eq!(old.source, [0, 0, 200, 120]);
        assert_eq!(new.source, [0, 0, 400, 240]);
    }

    #[test]
    fn a_move_cuts_and_places_before_it_commits_and_gtk_commits_the_window_last() {
        let rect = at(100, 80, 200, 120);
        let page = placed(rect, at(0, 0, 640, 400));
        let spot = Spot {
            at: (100, 80),
            over: true,
        };
        let cut = Cut {
            source: [0, 0, 200, 120],
            size: (200, 120),
        };
        assert_eq!(page.moving(None), [Step::Spot(spot), Step::Redraw]);
        let held = drawn(rect, 1);
        assert_eq!(
            page.moving(Some(held)),
            [Step::Cut(cut), Step::Spot(spot), Step::Commit, Step::Redraw]
        );
        assert_eq!(
            page.presenting(held),
            [Step::AskFrame, Step::Cut(cut), Step::Spot(spot)],
            "the present commits"
        );
    }

    #[test]
    fn a_surface_off_screen_waits_as_one_pixel_under_the_page() {
        let hidden = Placed {
            rect: at(100, 80, 200, 120),
            part: None,
            corner: (0, 30),
        };
        let steps = hidden.moving(Some(drawn(hidden.rect, 2)));
        let pixel = Cut {
            source: [0, 0, 1, 1],
            size: (1, 1),
        };
        let under = Spot {
            at: (0, 30),
            over: false,
        };
        assert_eq!(steps[..2], [Step::Cut(pixel), Step::Spot(under)]);
    }

    #[test]
    fn the_window_is_drawn_after_the_first_present_and_after_one_that_moved_the_surface() {
        let rect = at(100, 80, 200, 120);
        let page = placed(rect, at(0, 0, 640, 400));
        let held = drawn(rect, 1);
        assert_eq!(page.presented(None, held), [Step::Redraw]);
        assert_eq!(page.presented(Some(held), held), []);
        let cropped = placed(at(-150, 80, 200, 120), at(0, 0, 640, 400));
        let small = drawn(at(0, 0, 100, 120), 1);
        assert_eq!(cropped.presented(Some(small), held), [Step::Redraw]);
    }

    #[test]
    fn a_present_needs_a_change_and_the_last_frame_taken() {
        let mut pacing = Pacing::new(false);
        assert!(pacing.ready());
        pacing.presenting();
        pacing.changed();
        assert!(pacing.waiting() && pacing.owes() && !pacing.ready());
        pacing.taken();
        assert!(pacing.ready());
        pacing.presenting();
        pacing.taken();
        assert!(!pacing.ready(), "nothing changed");
        pacing.changed();
        pacing.presenting();
        pacing.not_presented();
        assert!(pacing.ready(), "a frame that did not go out is owed");
    }

    #[test]
    fn a_present_that_unwinds_leaves_its_frame_owed() {
        let mut pacing = Pacing::new(false);
        pacing.attempt().done();
        assert!(pacing.waiting() && !pacing.owes());
        pacing.taken();
        pacing.changed();
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _attempt = pacing.attempt();
            panic!("a draw's bug");
        }));
        assert!(unwound.is_err());
        assert!(pacing.ready(), "the frame is owed and none is waited for");
    }

    #[test]
    fn a_surface_off_screen_never_presents_and_is_drawn_again_once_back() {
        let mut pacing = Pacing::new(true);
        assert!(!pacing.ready());
        pacing.hide(false);
        pacing.presenting();
        pacing.taken();
        pacing.hide(false);
        pacing.clip(false);
        assert!(!pacing.owes(), "one that stayed on screen owes nothing");
        pacing.clip(true);
        pacing.changed();
        assert!(!pacing.on_screen() && !pacing.ready());
        pacing.hide(true);
        pacing.clip(false);
        assert!(!pacing.on_screen(), "still hidden");
        pacing.hide(false);
        assert!(pacing.ready());
    }

    #[test]
    fn a_surface_made_anew_waits_for_no_frame_of_the_lost_one() {
        let mut pacing = Pacing::new(false);
        pacing.presenting();
        assert!(pacing.anew().ready());
        pacing.hide(true);
        assert!(!pacing.anew().on_screen(), "a hidden one stays hidden");
    }

    #[test]
    #[should_panic(expected = "a present only when ready")]
    fn a_present_of_a_hidden_surface_is_a_bug() {
        Pacing::new(true).presenting();
    }
}
