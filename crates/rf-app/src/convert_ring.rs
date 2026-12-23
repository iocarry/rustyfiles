//! The convert ring (the converter's step 1c, Filee-style): the target formats of some files as a ring of slices around the pointer.
//! Opened two ways: a middle click on a file (the selection, when the file is part of it), or a drag that rests over the empty part
//! of the folder the files come from (where a drop would do nothing). A slice chosen (a click, or letting go of the drag on it)
//! converts the files to it; the middle, or anywhere away from the ring, does nothing.
//!
//! The rows are the right-click menu's "Dönüştür" submenu (`ctx_menu::convert_rows`), so the ring and the menu always offer the same
//! things and run the same work. This file is the ring's geometry (the slices, which one the pointer is on) and its look; `FolderView`
//! decides when it opens and what a choice does.
//!
//! THE LOOK (the user's: "a pie with a round hole in the middle, a zap in the middle, an arrow turning around it"): one slice a format,
//! a hair of space between slices, the slice under the pointer in the accent colour and pushed out a little; in the hole a disc with a
//! zap and an arrow that circles it. Opening, the slices are swept in clockwise one after the other while the ring settles to its
//! size. With animations off (Settings > Appearance, or Windows' own switch) it is all there at once and the arrow stands still.
//!
//! HOLDING ON A SLICE (the user's: "stay long on PDF and the others shrink and fade, PDF shows a settings icon; let go like that and
//! the conversion settings come"): after [`HOLD_MS`] on one slice the ring arms that slice's options. Choosing it then runs the row
//! as a Shift+click on the menu row does (`ctx_menu::with_options`): the row's settings dialog, where the row has one.

use std::f32::consts::{PI, TAU};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName as L;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::fluent_menu::{Item, Run, Sub};
use crate::theme::Palette;

/// How long the pointer rests (during a drag) before the ring opens.
pub const DWELL: Duration = Duration::from_millis(420);
/// How far the pointer may drift while it "rests".
pub const STILL_PX: f32 = 6.0;
/// At most this many slices: more would make them too thin for their names (a picture has about a dozen targets).
pub const MAX_TARGETS: usize = 14;
/// How long without a drag event before a ring opened by a drag closes (Esc ended the drag, or it left the window). Windows repeats
/// the drag-over event while the pointer rests, so a resting pointer keeps it open.
pub const QUIET: Duration = Duration::from_millis(300);

/// The hole's radius: inside it nothing is chosen.
pub const HOLE_R: f32 = 50.0;
/// The disc with the zap, in the middle of the hole, and the circle the arrow runs on.
const DISC_R: f32 = 24.0;
const ARROW_R: f32 = 37.0;
/// The space between two slices, in px along their middle.
const GAP_PX: f32 = 3.0;
/// How far the slice under the pointer stands out.
const LIFT_PX: f32 = 8.0;
/// The opening: each slice's own sweep, and its lag behind the one before it (the slices come one by one).
const SLICE_MS: f32 = 170.0;
const STAGGER_MS: f32 = 42.0;
const OPEN_MS: f32 = 300.0;
/// How long the pointer stays on one slice before its options are armed, and how long the others take to step back.
pub const HOLD_MS: f32 = 700.0;
const ARM_MS: f32 = 200.0;
/// One turn of the arrow.
const TURN_MS: f32 = 1600.0;

/// Whether a ring is open in some list: the other drop targets leave the drop effect to it meanwhile (`show_drop_effect`).
static OPEN: AtomicBool = AtomicBool::new(false);

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// How a ring was opened, which decides how it is used.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// A drag rests: letting go on a slice converts; going far from the ring closes it and the drag goes on.
    Drag,
    /// A middle click: a click (left or middle) on a slice converts, anywhere else closes it.
    Click,
}

/// A list's ring: the resting point being timed during a drag, the dragged files (taken once per drag) and the open ring.
#[derive(Default)]
pub struct RingState {
    pub open: Option<Ring>,
    /// Where the pointer is resting (list coordinates) and the timer's number.
    pub rest: Option<(Point<Pixels>, u64)>,
    pub serial: u64,
    /// The dragged files, and whether they all come from the list's folder.
    pub paths: Option<(Rc<Vec<PathBuf>>, bool)>,
    /// When a drag event last reached the list.
    pub seen: Option<Instant>,
    /// When a drag event last landed on a folder or program drop target inside the list
    /// (where a drop does something, so the convert ring must not open over it — issue 4576).
    pub over_target: Option<Instant>,
}

impl RingState {
    /// Ends the ring (a choice, a drop, or the drag left): what was open, if anything.
    pub fn end(&mut self) -> Option<Ring> {
        self.rest = None;
        self.paths = None;
        self.seen = None;
        self.over_target = None;
        if self.open.is_some() {
            OPEN.store(false, Ordering::Relaxed);
        }
        self.open.take()
    }

    /// Records that the current drag pointer is over a folder or program drop target in this list.
    pub fn note_target(&mut self, now: Instant) {
        self.over_target = Some(now);
    }

    /// Whether the drag pointer is currently over an item drop target (folder/program) in this list,
    /// which should receive the drop or spring-open instead of popping up the convert ring.
    pub fn target_blocks_open(&self, now: Instant) -> bool {
        self.over_target.is_some_and(|t| now.saturating_duration_since(t) <= QUIET)
    }

    /// Escape: puts an open ring away and says so, so the key does nothing else (it must not also clear the selection). With no
    /// ring open it changes nothing and is false. A ring opened by a drag only goes away: the drag is Windows' own and Esc cancels
    /// it there, so no drop comes.
    pub fn escape(&mut self) -> bool {
        self.end().is_some()
    }

    pub fn show(&mut self, ring: Ring) {
        OPEN.store(true, Ordering::Relaxed);
        self.open = Some(ring);
    }
}

/// Whether `a` and `b` are close enough to call the pointer still.
pub fn still(a: Point<Pixels>, b: Point<Pixels>) -> bool {
    let (dx, dy) = (f32::from(a.x - b.x), f32::from(a.y - b.y));
    dx * dx + dy * dy <= STILL_PX * STILL_PX
}

/// One target: its label and the work it starts (the menu row's own), or nested targets for a submenu slice (e.g. MOV -> ProRes).
#[derive(Clone)]
pub struct Target {
    pub label: SharedString,
    pub run: Run,
    pub children: Option<Vec<Target>>,
}

/// An open ring: its centre (in the list's own coordinates), its targets, the one under the pointer.
pub struct Ring {
    pub center: Point<Pixels>,
    pub targets: Vec<Target>,
    pub hot: Option<usize>,
    /// When `hot` last changed (the slice standing out eases in).
    pub hot_since: Instant,
    pub serial: u64,
    pub opened: Instant,
    pub mode: Mode,
}

impl Ring {
    pub fn new(center: Point<Pixels>, targets: Vec<Target>, serial: u64, mode: Mode) -> Ring {
        let now = Instant::now();
        Ring { center, targets, hot: None, hot_since: now, serial, opened: now, mode }
    }

    /// Puts the pointer at `(dx, dy)` from the centre; true when the slice under it changed. Far away chooses nothing.
    pub fn point_at(&mut self, dx: f32, dy: f32) -> bool {
        let h = hit(dx, dy, self.targets.len()).flatten();
        if h == self.hot {
            return false;
        }
        self.hot = h;
        self.hot_since = Instant::now();
        true
    }

    /// Whether the slice under the pointer has been held long enough for its options (see [`HOLD_MS`]).
    pub fn options_armed(&self) -> bool {
        self.hot.is_some() && self.hot_since.elapsed().as_secs_f32() * 1000.0 >= HOLD_MS
    }

    /// Replaces the current ring slices with the submenu of slice `idx`, keeping the same center and re-animating the opening.
    pub fn enter_sub(&mut self, idx: usize) -> bool {
        let Some(children) = self.targets.get_mut(idx).and_then(|t| t.children.take()) else {
            return false;
        };
        if children.is_empty() {
            return false;
        }
        let now = Instant::now();
        self.targets = children;
        self.hot = None;
        self.hot_since = now;
        self.opened = now;
        self.mode = Mode::Click;
        true
    }
}

/// The menu's rows that can be a target: enabled actions (the hint rows and separators are not).
/// A submenu becomes a single slice that opens its children as a second-level ring when chosen.
pub fn targets_of(rows: Vec<Item>) -> Vec<Target> {
    let mut out = Vec::new();
    for row in rows {
        match row {
            Item::Action { label, enabled: true, run, .. } => out.push(Target { label, run, children: None }),
            Item::Sub { label, items: Sub::Items(items), click, .. } => {
                let children = targets_of(items.to_vec());
                if !children.is_empty() {
                    let run = click.unwrap_or_else(|| Rc::new(|_, _| {}));
                    out.push(Target { label, run, children: Some(children) });
                }
            }
            _ => {}
        }
    }
    out
}

/// The ring's outer radius for `n` slices: wide enough at its middle for a short name in each slice, between 124 and 170.
pub fn outer_radius(n: usize) -> f32 {
    // the slice's chord at the middle radius must hold about 52 px of name
    let mid = if n <= 2 { 0.0 } else { 26.0 / (PI / n as f32).sin() };
    (2.0 * mid - HOLE_R).clamp(HOLE_R + 74.0, 170.0)
}

/// Half the side of the square a ring of `n` slices is drawn in: the ring, a held slice standing out, and a little room.
pub fn box_half(n: usize) -> f32 {
    outer_radius(n) + LIFT_PX + 6.0 + 4.0
}

/// Where a ring of `n` slices asked for at `at` is put so that all of it is inside the window (`size`, window coordinates): where it
/// was asked for (the user, 2026-12-10: "open it exactly where I middle-clicked"), moved in only as far as the window's own edge
/// needs, as nothing can be drawn past it. A window smaller than the ring gets it in its middle. (The ring is drawn on the window's
/// top layer, so a part of it over the toolbar takes its clicks too.)
pub fn fit_center(at: Point<Pixels>, size: Size<Pixels>, n: usize) -> Point<Pixels> {
    let m = box_half(n);
    let fit = |v: f32, len: f32| if len < 2.0 * m { len / 2.0 } else { v.clamp(m, len - m) };
    point(px(fit(f32::from(at.x), f32::from(size.width))), px(fit(f32::from(at.y), f32::from(size.height))))
}

/// The angle of the middle of slice `i` of `n` (radians, 0 = right, growing clockwise on the screen), the first at the top.
pub fn angle(i: usize, n: usize) -> f32 {
    -PI / 2.0 + i as f32 * TAU / n.max(1) as f32
}

/// What the pointer at `(dx, dy)` from the centre means: `Some(Some(i))` on slice `i`, `Some(None)` in the hole (nothing chosen),
/// `None` far outside the ring (a drag's ring closes and the drag goes on).
pub fn hit(dx: f32, dy: f32, n: usize) -> Option<Option<usize>> {
    let d = (dx * dx + dy * dy).sqrt();
    if d < HOLE_R || n == 0 {
        return Some(None);
    }
    if d > outer_radius(n) + 48.0 {
        return None;
    }
    let a = dy.atan2(dx);
    let step = TAU / n as f32;
    // the slice whose middle is nearest by angle
    let from_first = (a - angle(0, n)).rem_euclid(TAU);
    Some(Some(((from_first / step).round() as usize) % n))
}

/// The settling curve: a quick rise that overshoots a touch and comes back.
fn ease_out_back(t: f32) -> f32 {
    let c1 = 1.2;
    let c3 = c1 + 1.0;
    let x = t - 1.0;
    1.0 + c3 * x * x * x + c1 * x * x
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How far slice `i` is in its opening, 0 to 1, `ms` after the ring opened.
fn slice_progress(i: usize, ms: f32) -> f32 {
    ((ms - i as f32 * STAGGER_MS) / SLICE_MS).clamp(0.0, 1.0)
}

/// Points along a circle of radius `r` around `c` from angle `a0` to `a1`.
fn arc(c: (f32, f32), r: f32, a0: f32, a1: f32, out: &mut Vec<Point<Pixels>>) {
    let steps = (((a1 - a0).abs() * r) / 4.0).ceil().max(2.0) as usize;
    for k in 0..=steps {
        let a = a0 + (a1 - a0) * k as f32 / steps as f32;
        out.push(point(px(c.0 + a.cos() * r), px(c.1 + a.sin() * r)));
    }
}

fn fill(points: &[Point<Pixels>]) -> Option<Path> {
    let mut b = PathBuilder::fill();
    b.add_polygon(points, true);
    b.build().ok()
}

fn stroke(points: &[Point<Pixels>], width: f32, closed: bool) -> Option<Path> {
    let mut b = PathBuilder::stroke(px(width));
    b.add_polygon(points, closed);
    b.build().ok()
}

impl Ring {
    /// The ring drawn around `at` (in its parent's coordinates; the parent's own size does not matter). The caller asks for the next frame
    /// while it is open and animations are on: the arrow keeps turning.
    pub fn render(&self, p: &Palette, at: Point<Pixels>) -> AnyElement {
        let n = self.targets.len();
        let outer = outer_radius(n);
        let animate = crate::settings::animations();
        let ms = if animate { self.opened.elapsed().as_secs_f32() * 1000.0 } else { 10_000.0 };
        let hot_ms = if animate { self.hot_since.elapsed().as_secs_f32() * 1000.0 } else { 10_000.0 };
        let (cx_, cy_) = (f32::from(at.x), f32::from(at.y));
        // the whole ring settles from a little smaller as it opens
        let grow = 0.86 + 0.14 * ease_out_back((ms / OPEN_MS).clamp(0.0, 1.0));
        let turn = if animate { (ms / TURN_MS) * TAU } else { 0.0 };
        let hot = self.hot;
        let lift = LIFT_PX * ease_out_cubic(hot_ms / 110.0);
        // the disc in the hole pops up as the ring opens
        let pop = ease_out_back((ms / (OPEN_MS * 0.8)).clamp(0.0, 1.0));
        // held on one slice: the others step back (thinner, fainter) and the held one shows a gear
        let real_hot_ms = self.hot_since.elapsed().as_secs_f32() * 1000.0;
        let arm = if hot.is_none() || real_hot_ms < HOLD_MS {
            0.0
        } else if animate {
            ease_out_cubic((real_hot_ms - HOLD_MS) / ARM_MS)
        } else {
            1.0
        };

        let surface = p.card_bg;
        let line = p.border;
        let accent = p.accent;
        // the hole hides what is under it, a shade darker than the slices: an empty ring, not a window onto the list
        let hole = p.content_bg;
        let shadow = gpui_kit::black().opacity(if p.dark { 0.35 } else { 0.14 });

        let painter = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let o = (f32::from(bounds.origin.x) + cx_, f32::from(bounds.origin.y) + cy_);
                let step = TAU / n.max(1) as f32;
                let open = ease_out_cubic(ms / OPEN_MS);
                if open > 0.0 {
                    let mut pts = Vec::new();
                    arc(o, (HOLE_R - GAP_PX) * grow, 0.0, TAU, &mut pts);
                    if let Some(path) = fill(&pts) {
                        window.paint_path(path, hole.opacity(0.94 * open));
                    }
                }
                for i in 0..n {
                    let t = slice_progress(i, ms);
                    if t <= 0.0 {
                        continue;
                    }
                    let is_hot = hot == Some(i);
                    let r_in = HOLE_R * grow;
                    let r_out = outer * grow + if is_hot { lift + 6.0 * arm } else { -28.0 * arm };
                    let t = if is_hot { t } else { t * (1.0 - 0.72 * arm) };
                    let mid_r = (r_in + r_out) / 2.0;
                    let half_gap = (GAP_PX / 2.0) / mid_r;
                    // the slice is swept clockwise from its start edge
                    let a0 = angle(i, n) - step / 2.0 + half_gap;
                    let full = step - 2.0 * half_gap;
                    let a1 = a0 + full * ease_out_cubic(t);
                    let mut pts = Vec::new();
                    arc(o, r_out, a0, a1, &mut pts);
                    arc(o, r_in, a1, a0, &mut pts);
                    // a soft shadow a few px under the slice
                    let shade: Vec<Point<Pixels>> = pts.iter().map(|q| point(q.x, q.y + px(3.))).collect();
                    if let Some(path) = fill(&shade) {
                        window.paint_path(path, shadow.opacity(shadow.a * t));
                    }
                    let body = if is_hot { accent } else { surface };
                    if let Some(path) = fill(&pts) {
                        window.paint_path(path, body.opacity(t * if is_hot { 1.0 } else { 0.97 }));
                    }
                    if !is_hot && let Some(path) = stroke(&pts, 1.0, true) {
                        window.paint_path(path, line.opacity(t));
                    }
                }
                // the arrow circling the disc: three quarters of a circle and a head at its leading end
                if open > 0.0 {
                    let a0 = turn;
                    let a1 = turn + 1.5 * PI * open;
                    let mut pts = Vec::new();
                    arc(o, ARROW_R, a0, a1, &mut pts);
                    if let Some(path) = stroke(&pts, 2.4, false) {
                        window.paint_path(path, accent.opacity(open));
                    }
                    // the head: a small triangle pointing along the circle, clockwise
                    let tip = (o.0 + a1.cos() * ARROW_R, o.1 + a1.sin() * ARROW_R);
                    let (tx, ty) = (-a1.sin(), a1.cos());
                    let (nx, ny) = (a1.cos(), a1.sin());
                    let head = [
                        point(px(tip.0 + tx * 6.0), px(tip.1 + ty * 6.0)),
                        point(px(tip.0 - tx * 2.0 + nx * 5.0), px(tip.1 - ty * 2.0 + ny * 5.0)),
                        point(px(tip.0 - tx * 2.0 - nx * 5.0), px(tip.1 - ty * 2.0 - ny * 5.0)),
                    ];
                    if let Some(path) = fill(&head) {
                        window.paint_path(path, accent.opacity(open));
                    }
                }
                // the disc in the middle, and a filled zap on it (the icon set's zap is only an outline)
                let r = DISC_R * pop.max(0.0);
                if r > 1.0 {
                    let mut pts = Vec::new();
                    arc(o, r, 0.0, TAU, &mut pts);
                    if let Some(path) = fill(&pts) {
                        window.paint_path(path, surface);
                    }
                    if let Some(path) = stroke(&pts, 1.0, true) {
                        window.paint_path(path, line);
                    }
                    // Lucide's zap on its 24 px grid, as one polygon, drawn 20 px high
                    let s = 20.0 / 24.0 * pop.clamp(0.0, 1.0);
                    let zap: Vec<Point<Pixels>> = [(13.0, 2.0), (3.0, 14.0), (12.0, 14.0), (11.0, 22.0), (21.0, 10.0), (12.0, 10.0)]
                        .iter()
                        .map(|(x, y)| point(px(o.0 + (x - 12.0) * s), px(o.1 + (y - 12.0) * s)))
                        .collect();
                    if let Some(path) = fill(&zap) {
                        window.paint_path(path, accent);
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        // the names, each in the middle of its slice
        let mut labels = Vec::new();
        for (i, t) in self.targets.iter().enumerate() {
            let k = slice_progress(i, ms);
            if k <= 0.0 {
                continue;
            }
            let is_hot = hot == Some(i);
            let k = if is_hot { k } else { k * (1.0 - 0.72 * arm) };
            let r_in = HOLE_R * grow;
            let r_out = outer * grow + if is_hot { lift + 6.0 * arm } else { -28.0 * arm };
            let mid = (r_in + r_out) / 2.0;
            let a = angle(i, n);
            let (x, y) = (cx_ + a.cos() * mid, cy_ + a.sin() * mid);
            labels.push(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(0.))
                    .h(px(0.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(ease_out_cubic(k))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .whitespace_nowrap()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_hot { p.accent_text } else { p.text })
                            .child(t.label.clone())
                            .when(is_hot && arm > 0.0, |d| {
                                d.child(div().opacity(arm).mt(px(2. * arm)).child(Icon::new(L::Settings).size(px(13.)).text_color(p.accent_text)))
                            }),
                    ),
            );
        }

        div().absolute().inset_0().child(painter).children(labels).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{HOLE_R, ease_out_back, fit_center, hit, outer_radius, slice_progress};

    #[test]
    fn the_first_slice_is_at_the_top_and_the_pointer_picks_the_nearest() {
        let n = 6;
        let r = (HOLE_R + outer_radius(n)) / 2.0;
        assert_eq!(hit(0.0, -r, n), Some(Some(0)));
        // to the right (a quarter of the way round): 1.5 of 6 rounds to 2
        assert_eq!(hit(r, 0.0, n), Some(Some(2)));
        assert_eq!(hit(0.0, r, n), Some(Some(3)));
        // a little left of the top is still slice 0, not slice 5
        assert_eq!(hit(-10.0, -r, n), Some(Some(0)));
    }

    #[test]
    fn the_hole_chooses_nothing_and_far_away_leaves_the_ring() {
        assert_eq!(hit(5.0, 5.0, 4), Some(None));
        assert_eq!(hit(0.0, -(HOLE_R - 1.0), 4), Some(None));
        assert_eq!(hit(0.0, -(outer_radius(4) + 200.0), 4), None);
        assert_eq!(hit(80.0, 80.0, 0), Some(None), "no targets, nothing to pick");
    }

    #[test]
    fn more_slices_make_a_wider_ring_within_limits() {
        assert!(outer_radius(3) >= HOLE_R + 74.0);
        assert!(outer_radius(12) > outer_radius(6));
        assert_eq!(outer_radius(40), 170.0);
    }

    #[test]
    fn a_ring_stays_where_it_was_asked_for_unless_the_window_edge_cuts_it() {
        use gpui_kit::{point, px, size};
        let list = size(px(800.), px(600.));
        let m = outer_radius(12) + 18.0;
        // near the top-left corner of the window: pushed in only as far as the window's edge needs
        let c = fit_center(point(px(30.), px(20.)), list, 12);
        assert_eq!((f32::from(c.x), f32::from(c.y)), (m, m));
        // in the middle: left where it was
        let c = fit_center(point(px(400.), px(300.)), list, 12);
        assert_eq!((f32::from(c.x), f32::from(c.y)), (400., 300.));
        // a list too small for the ring: its middle
        let c = fit_center(point(px(10.), px(10.)), size(px(200.), px(150.)), 12);
        assert_eq!((f32::from(c.x), f32::from(c.y)), (100., 75.));
    }

    #[test]
    fn escape_puts_an_open_ring_away_and_is_false_when_none_is_open() {
        use super::{Mode, Ring, RingState, is_open};
        use gpui_kit::{point, px};
        let mut st = RingState::default();
        assert!(!st.escape(), "no ring: Esc is the list's own");
        for mode in [Mode::Click, Mode::Drag] {
            st.show(Ring::new(point(px(10.), px(10.)), Vec::new(), 1, mode));
            assert!(is_open());
            assert!(st.escape());
            assert!(st.open.is_none() && !is_open());
            assert!(!st.escape(), "the second Esc is the list's");
        }
    }

    #[test]
    fn the_opening_sweeps_slice_after_slice_and_settles() {
        assert_eq!(slice_progress(0, 0.0), 0.0);
        assert!(slice_progress(0, 100.0) > slice_progress(5, 100.0));
        assert_eq!(slice_progress(13, 1000.0), 1.0);
        assert!((ease_out_back(1.0) - 1.0).abs() < 1e-5);
        assert!(ease_out_back(0.0).abs() < 1e-5);
    }

    /// Issue 4576: resting a drag over a subfolder or program drop target must not pop up the
    /// convert ring; once the pointer leaves the target and rests on empty space for `DWELL`,
    /// the ring is allowed again.
    #[test]
    fn hovering_an_item_drop_target_blocks_the_drag_ring_until_it_leaves() {
        use super::{DWELL, QUIET, RingState};
        use std::time::{Duration, Instant};

        let t0 = Instant::now();
        let mut st = RingState::default();
        assert!(!st.target_blocks_open(t0));

        st.note_target(t0);
        assert!(st.target_blocks_open(t0));
        assert!(st.target_blocks_open(t0 + QUIET));
        assert!(!st.target_blocks_open(t0 + QUIET + Duration::from_millis(1)));
        assert!(!st.target_blocks_open(t0 + DWELL), "DWELL exceeds QUIET so resting on empty space opens on time");

        st.note_target(t0 + Duration::from_millis(100));
        assert!(st.target_blocks_open(t0 + Duration::from_millis(200)));
        st.end();
        assert!(!st.target_blocks_open(t0 + Duration::from_millis(200)));
    }
}
