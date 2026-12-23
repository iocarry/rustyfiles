//! One tab's content: a location, its listing, selection, and the details view.
//!
//! Listing runs on a dedicated thread and streams batches back; the UI thread only
//! merges batches and paints. Navigating away cancels the in-flight listing.

#[cfg(target_os = "linux")]
use crate::gpui_platform_windows;
use crate::t;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui_kit::assets::IconName as L;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rf_core::entry::Filter;
use rf_core::{Entry, History, Location, SortDir, SortKey, SortSpec, SortThen, format};

use crate::actions::*;
use crate::icons::{self, Category};
use crate::image_cache::ImageCache;
use crate::places::{self, Places};
use crate::theme::{self, Palette};

/// Details columns that are as wide as what they show.
mod auto_cols;
/// The text of the heatmap's age column.
mod file_age;
/// The folded groups of the folders left lately, for Back and Up.
mod fold_memory;
/// Columns for any Windows property (the "Diğer sütunlar…" columns).
pub(crate) mod prop_cols;
/// The Photos layout: justified rows of pictures under month headers.
mod photos;
/// Combined duration of selected media files for the status bar.
mod sel_duration;
pub(crate) use sel_duration::SelectionDuration;
/// Sorting by tag, by path and by sync state.
pub(crate) mod sort_ext;
/// The marks of a compared split tab ("Panelleri karşılaştır").
pub(crate) mod compare;

#[derive(Clone)]
pub(crate) enum RenameInput {
    Single(Entity<gpui_kit::component::input::InputState>),
    Multi(Entity<gpui_kit::component::input::TextareaState>),
}

impl RenameInput {
    pub(crate) fn focus(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Single(s) => s.update(cx, |s, cx| s.focus(window, cx)),
            Self::Multi(s) => s.update(cx, |s, cx| s.focus(window, cx)),
        }
    }

    pub(crate) fn value(&self, cx: &App) -> SharedString {
        match self {
            Self::Single(s) => s.read(cx).value(),
            Self::Multi(s) => s.read(cx).value(),
        }
    }

    pub(crate) fn insert(&self, text: String, window: &mut Window, cx: &mut App) {
        match self {
            Self::Single(s) => s.update(cx, |s, cx| s.insert(text, window, cx)),
            Self::Multi(s) => s.update(cx, |s, cx| s.insert(text, window, cx)),
        }
    }

    pub(crate) fn set_selected_range(&self, range: std::ops::Range<usize>, cx: &mut App) {
        match self {
            Self::Single(s) => s.update(cx, |s, cx| s.set_selected_range(range, cx)),
            Self::Multi(s) => s.update(cx, |s, cx| s.set_selected_range(range, cx)),
        }
    }

    pub(crate) fn set_context_menu_enabled(&self, enabled: bool, cx: &mut App) {
        match self {
            Self::Single(s) => s.update(cx, |s, _| s.set_context_menu_enabled(enabled)),
            Self::Multi(s) => s.update(cx, |s, _| s.set_context_menu_enabled(enabled)),
        }
    }

    pub(crate) fn handle_rtl_key_down<T: 'static>(&self, ev: &KeyDownEvent, cx: &mut Context<T>) {
        match self {
            Self::Single(s) => crate::rtl::handle_key_down(s, ev, cx),
            Self::Multi(s) => crate::rtl::handle_key_down(s, ev, cx),
        }
    }
    pub(crate) fn handle_rtl_action(&self, action: &dyn Action, window: &Window, cx: &mut App) {
        match self {
            Self::Single(s) => crate::rtl::handle_action(s, action, window, cx),
            Self::Multi(s) => crate::rtl::handle_action(s, action, window, cx),
        }
    }

    fn capture_rtl_actions(&self, div: Div) -> Div {
        use gpui_kit::base::actions::{SelectLeft, SelectRight};
        use gpui_kit::base::input::{MoveLeft, MoveRight};
        div.capture_action({
            let input = self.clone();
            move |action: &MoveLeft, window, cx| input.handle_rtl_action(action, window, cx)
        })
        .capture_action({
            let input = self.clone();
            move |action: &MoveRight, window, cx| input.handle_rtl_action(action, window, cx)
        })
        .capture_action({
            let input = self.clone();
            move |action: &SelectLeft, window, cx| input.handle_rtl_action(action, window, cx)
        })
        .capture_action({
            let input = self.clone();
            move |action: &SelectRight, window, cx| input.handle_rtl_action(action, window, cx)
        })
    }

    /// Renders this editor for single-line rename slots (Details, Columns, List, Cards, Photos).
    pub(crate) fn render_single(&self, text_size: Option<Pixels>, lift: Pixels, px_1: bool, text_xs: bool) -> AnyElement {
        let rtl_font: gpui_kit::AbsoluteLength = match text_size {
            Some(sz) => sz.into(),
            None if text_xs => rems(0.75).into(),
            None => rems(0.875).into(),
        };
        match self {
            Self::Single(inp) => crate::rtl::selection(
                inp,
                rtl_font,
                crate::text_menu::input(inp)
                    .appearance(false)
                    .small()
                    .when(px_1, |d| d.px_1())
                    .when(!px_1, |d| d.px_0())
                    .when(text_xs, |d| d.text_xs())
                    .when_some(text_size, |d, sz| d.text_size(sz))
                    .when(lift != px(0.), |d| d.mt(-lift)),
            )
            .into_any_element(),
            Self::Multi(inp) => crate::rtl::selection(
                inp,
                rtl_font,
                crate::text_menu::textarea(inp)
                    .appearance(false)
                    .small()
                    .when(px_1, |d| d.px_1())
                    .when(!px_1, |d| d.px_0())
                    .when(text_xs, |d| d.text_xs())
                    .when_some(text_size, |d, sz| d.text_size(sz))
                    .when(lift != px(0.), |d| d.mt(-lift)),
            )
            .into_any_element(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Details,
    Grid,
    /// Finder-style Miller columns.
    Columns,
}

/// Look of the grid view (Files: Grid, Cards, List).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GridStyle {
    #[default]
    Tiles,
    /// Wide tiles with type and size next to the picture.
    Cards,
    /// Small icon + name, many per row.
    List,
    /// Pictures in justified rows at their own shapes, a header per month (`photos.rs`).
    Photos,
}

/// What the Photos layout was made for: the view's generation, the width and the target row height in px, the known shapes.
type PhotoKey = (u64, i32, i32, u32);

/// The Recent list on Home: which items its created-at filter keeps. The list itself is a feed, not a folder, so it has no
/// column headers; these are the two filters the user asked for (created and size).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RecentWhen {
    #[default]
    Any,
    Day,
    Week,
    Month,
}

impl RecentWhen {
    const ALL: [Self; 4] = [Self::Any, Self::Day, Self::Week, Self::Month];

    fn label(self) -> &'static str {
        match self {
            Self::Any => t!("Tümü"),
            Self::Day => t!("Son 24 saat"),
            Self::Week => t!("Son 7 gün"),
            Self::Month => t!("Son 30 gün"),
        }
    }

    /// Whether an item created at `created_ms` is kept; an unknown time is kept (nothing is hidden for a missing stamp).
    fn keeps(self, created_ms: Option<i64>, now_ms: i64) -> bool {
        let Some(at) = created_ms else { return true };
        let age = now_ms.saturating_sub(at);
        match self {
            Self::Any => true,
            Self::Day => age <= 86_400_000,
            Self::Week => age <= 7 * 86_400_000,
            Self::Month => age <= 30 * 86_400_000,
        }
    }
}

/// The Recent list's size filter. Folders and items whose size is unknown stay: the filter is about files it can judge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RecentSize {
    #[default]
    Any,
    Small,
    Medium,
    Large,
}

impl RecentSize {
    const ALL: [Self; 4] = [Self::Any, Self::Small, Self::Medium, Self::Large];
    const MB: u64 = 1024 * 1024;

    fn label(self) -> &'static str {
        match self {
            Self::Any => t!("Tümü"),
            Self::Small => t!("1 MB'tan küçük"),
            Self::Medium => t!("1-100 MB"),
            Self::Large => t!("100 MB'tan büyük"),
        }
    }

    fn keeps(self, size: Option<u64>, is_dir: bool) -> bool {
        if is_dir {
            return true;
        }
        let Some(bytes) = size else { return true };
        match self {
            Self::Any => true,
            Self::Small => bytes < Self::MB,
            Self::Medium => (Self::MB..=100 * Self::MB).contains(&bytes),
            Self::Large => bytes > 100 * Self::MB,
        }
    }
}

/// The order of Home's Recent feed: the way Windows keeps it (newest first), or by file size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum RecentSort {
    #[default]
    Opened,
    SizeAsc,
    SizeDesc,
}

/// Orders the Recent feed: `Opened` keeps the order the feed came in, the size orders put folders (no file size) with the
/// smallest. Pure, so the feed's order can be checked without a window.
fn sort_recent(items: &mut [places::Recent], sort: RecentSort) {
    match sort {
        RecentSort::Opened => {}
        RecentSort::SizeAsc => items.sort_by_key(|r| r.size.unwrap_or(0)),
        RecentSort::SizeDesc => items.sort_by_key(|r| std::cmp::Reverse(r.size.unwrap_or(0))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    None,
    Type,
    Modified,
    Size,
    Name,
    Created,
    /// The modified date by calendar year / month / day (newest first).
    Year,
    Month,
    Day,
    /// The item's first tag (needs the tag store: computed on the UI thread only).
    Tag,
    /// The folder the item is in (search results).
    Folder,
    /// The value of a Windows property column. Needs the values read first, so the groups come from the property state.
    Property,
}

impl GroupBy {
    /// Stored in folder layouts and (by name) in the settings.
    pub const ALL: [(GroupBy, &'static str); 11] = [
        (GroupBy::None, "none"),
        (GroupBy::Name, "name"),
        (GroupBy::Type, "type"),
        (GroupBy::Modified, "modified"),
        (GroupBy::Size, "size"),
        (GroupBy::Created, "created"),
        (GroupBy::Year, "year"),
        (GroupBy::Month, "month"),
        (GroupBy::Day, "day"),
        (GroupBy::Tag, "tag"),
        (GroupBy::Folder, "folder"),
    ];

    pub fn index(self) -> u8 {
        Self::ALL.iter().position(|(g, _)| *g == self).unwrap_or(0) as u8
    }

    pub fn from_index(i: u8) -> GroupBy {
        Self::ALL.get(i as usize).map_or(GroupBy::None, |(g, _)| *g)
    }

    /// Keys that need more than the entry itself (see [`view_from_sorted`]'s `extra`).
    fn needs_extra(self) -> bool {
        matches!(self, GroupBy::Tag | GroupBy::Folder | GroupBy::Property)
    }
}

const MONTHS: [&str; 12] = ["Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim", "Kasım", "Aralık"];

type HoverMedia = Vec<(&'static str, String)>;

/// The date and the size a file had when its details were read. A file written again under the same name has another stamp.
type HoverStamp = (i64, u64);
type HoverMediaMap = HashMap<PathBuf, (HoverStamp, Arc<HoverMedia>)>;

fn hover_media_cache() -> &'static parking_lot::Mutex<HoverMediaMap> {
    static CACHE: std::sync::OnceLock<parking_lot::Mutex<HoverMediaMap>> = std::sync::OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// The details kept for `path`, if they were read from the file as it is now (`stamp`). Pure.
///
/// WHY (issue 3413, 1.2.2: five PNGs of 16 to 512 px exported again from Illustrator under the same names showed each other's
/// sizes in the hover card, with the right names). The details were kept by the path alone and never read again, so a file
/// replaced under its name showed the picture size, the duration or the page count of the file that had been there before,
/// until rustyfiles was restarted.
fn hover_media_kept(map: &HoverMediaMap, path: &Path, stamp: HoverStamp) -> Option<Arc<HoverMedia>> {
    map.get(path).filter(|(read_for, _)| *read_for == stamp).map(|(_, media)| media.clone())
}

fn hover_media_pending() -> &'static parking_lot::Mutex<HashSet<PathBuf>> {
    static PENDING: std::sync::OnceLock<parking_lot::Mutex<HashSet<PathBuf>>> = std::sync::OnceLock::new();
    PENDING.get_or_init(Default::default)
}

/// The width of the card's column of labels ("Type", "Date modified" ...): one width, so that the values stand in a line.
const TIP_LABEL_W: f32 = 96.;

/// How many items PageUp / PageDown move: Shift+PageUp / Shift+PageDown extend the selection by the same page, so that the two
/// agree on what a page is.
const PAGE_STEP: isize = 20;

/// How long the pointer rests on an item before its details card comes. The toolkit's own half second showed the card on
/// every short stop of the pointer while moving through a folder (felt as disturbing, 2026-12-05); a second is about what File Explorer's own tip takes.
pub(crate) const ITEM_TIP_DELAY: std::time::Duration = std::time::Duration::from_millis(1000);

/// The card an item shows when the pointer rests on it: its name with a dot in its kind's colour, then its details as a table
/// with the labels dimmed, so that the eye finds the value it is after, and its Git state spelled out.
///
/// It was plain lines of "label: value" in one colour. The letters beside the names
/// (M, U, I) should say what they mean in it, and the card should be designed (lighter colour, spacing). A card of
/// title and supporting text at about 320 wide is what Material calls a rich tooltip; the rest is ordinary table typography.
pub(crate) fn item_tip_card(
    entry: &Entry,
    path: Option<&PathBuf>,
    folder_size: Option<String>,
    media: &[(&'static str, String)],
    git: Option<rf_win::git::FileState>,
    p: &Palette,
    window: &Window,
    card_w: f32,
) -> AnyElement {
    // the name uses the same right to left display helper as the rows so a Persian name keeps its extension on the right (issue 3528)
    // A long right-to-left name is split into lines here, as a grid tile does: wrapped by GPUI, its lines came out in the
    // wrong order, the end of the name on the first row (issue 3462). The card gives the title at most three lines
    // (`estimate_card_size`), so the split takes three too, measured at the title's own text size.
    let name = entry.shown();
    let title_text = if crate::rtl::has_rtl(name) {
        let style = window.text_style();
        let width = |s: &str| {
            let text: SharedString = s.to_string().into();
            let run = style.to_run(text.len());
            window.text_system().shape_line(text, px(14.), &[run], None).width
        };
        // the card's content is the window width less padding and border (22 px, see the caller), then the dot and its gap
        let lines = rtl_lines(name, px(card_w - 38.), 3, &width);
        div()
            .flex_1()
            .min_w_0()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text)
            .text_right()
            .children(lines.into_iter().map(|line| {
                div().w_full().whitespace_nowrap().overflow_hidden().text_ellipsis().child(crate::rtl::display_text(&line))
            }))
            .into_any_element()
    } else {
        div().flex_1().min_w_0().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(crate::rtl::display_text(name)).into_any_element()
    };
    let title = h_flex()
        .items_start()
        .gap_2()
        .child(div().mt(px(6.)).size(px(8.)).flex_shrink_0().rounded_full().bg(theme::kind_color(icons::category(entry), p.dark)))
        .child(title_text);
    let Some(path) = path else {
        return title.into_any_element();
    };
    let line = |label: SharedString, value: AnyElement| {
        h_flex()
            .items_start()
            .gap_3()
            .child(div().w(px(TIP_LABEL_W)).flex_shrink_0().text_color(p.text_tertiary).child(label))
            .child(div().flex_1().min_w_0().text_color(p.text_secondary).child(value))
    };
    let mut table = v_flex().gap(px(4.)).text_xs().line_height(px(16.));
    for (label, value) in crate::preview::item_property_rows(path, entry, folder_size, media) {
        table = table.child(line(label.into(), div().child(value).into_any_element()));
    }
    if let Some(state) = git {
        let (letter, color) = git_style(state);
        let badge = div().px(px(5.)).rounded(px(3.)).bg(color.opacity(0.16)).text_color(color).font_weight(FontWeight::SEMIBOLD).child(letter);
        table = table.child(line("Git".into(), h_flex().gap_2().child(badge).child(git_label(state)).into_any_element()));
    }
    // the card fills the hover window's content box, which is the window's width less its padding and border (22 px): with its own
    // 220 px minimum it stood 22 px wider than a 220 px window and the window cut the end of a wrapped name off (issue 3121)
    v_flex().w_full().py(px(2.)).gap(px(8.)).child(title).child(div().h(px(1.)).bg(p.divider)).child(table).into_any_element()
}

/// What a folder's hover card shows as its size, from where the folder's measurement stands: with Settings › "Calculate a folder's
/// size on hover" (`live`) the line is always there ("Calculating size…" until the walk has counted something, then the running
/// total as in the Size column); without it only a finished size is.
fn tip_size_text(size: Option<DirSize>, on_disk: bool, live: bool) -> Option<String> {
    if !live {
        return size.and_then(|z| z.measured_text(on_disk));
    }
    Some(match size {
        Some(z @ (DirSize::Done(_) | DirSize::Partial(1..))) => z.text(on_disk),
        _ => t!("Boyut hesaplanıyor…").to_string(),
    })
}

/// Whether a hover measurement is due for a folder whose size stands at `size`: never asked for, or Everything did not know it
/// (as the "Calculate size" link, which shows for those too).
fn hover_wants_size(size: Option<DirSize>) -> bool {
    size.is_none_or(|z| z == DirSize::Unknown)
}

/// What the day groups of a date compare a time with: worked out once for a whole list, not once per entry.
struct DayCtx {
    now: chrono::DateTime<chrono::Local>,
    today: chrono::NaiveDate,
    today_week: chrono::IsoWeek,
    last_week: chrono::IsoWeek,
    last_month: (i32, u32),
}

impl DayCtx {
    fn new(now: chrono::DateTime<chrono::Local>) -> Self {
        use chrono::Datelike;
        let today = now.date_naive();
        let last_month = if now.month() == 1 { (now.year() - 1, 12) } else { (now.year(), now.month() - 1) };
        DayCtx { now, today, today_week: today.iso_week(), last_week: (today - chrono::Duration::days(7)).iso_week(), last_month }
    }

    /// A time as the local calendar shows it, or None for no time. Only 0 is no time: a negative one is a real date
    /// before 1970 (issue 2615).
    fn local(&self, ms: i64) -> Option<chrono::NaiveDateTime> {
        use chrono::TimeZone;
        chrono::Local.timestamp_millis_opt(ms).single().filter(|_| ms != 0).map(|t| t.naive_local())
    }
}

/// "Today / yesterday / this week / last week ..." of a time, newest first.
///
/// (Discussion 1095: "when grouping by date, there are no these groups: in the future, last week, last month, last year", as
/// Directory Opus has them; File Explorer has last week and last month too.)
#[cfg(test)]
fn relative_day(ms: i64, now: chrono::DateTime<chrono::Local>) -> (u32, &'static str) {
    relative_day_in(ms, &DayCtx::new(now))
}

fn relative_day_in(ms: i64, ctx: &DayCtx) -> (u32, &'static str) {
    use chrono::Datelike;
    let Some(t) = ctx.local(ms) else {
        return (10, "Bilinmiyor");
    };
    let (day, now) = (t.date(), &ctx.now);
    let days = (ctx.today - day).num_days();
    match days {
        d if d < 0 => (0, "Gelecekte"),
        0 => (1, "Bugün"),
        1 => (2, "Dün"),
        d if d < 7 && day.iso_week() == ctx.today_week => (3, "Bu hafta"),
        d if d < 14 && day.iso_week() == ctx.last_week => (4, "Geçen hafta"),
        _ if t.year() == now.year() && t.month() == now.month() => (5, "Bu ay"),
        _ if (t.year(), t.month()) == ctx.last_month => (6, "Geçen ay"),
        _ if t.year() == now.year() => (7, "Bu yıl"),
        _ if t.year() == now.year() - 1 => (8, "Geçen yıl"),
        _ => (9, "Daha eski"),
    }
}

/// The calendar year, month and day of a time, for Group by Year, Month and Day.
fn calendar_parts(ctx: &DayCtx, ms: i64) -> Option<(u32, u32, u32)> {
    use chrono::Datelike;
    let t = ctx.local(ms)?;
    Some((t.year().clamp(0, 9999) as u32, t.month(), t.day()))
}

/// The order of a calendar group (the newest first). It tells the group apart, so its label is made once per group.
fn calendar_rank(g: GroupBy, (y, m, d): (u32, u32, u32)) -> u32 {
    match g {
        GroupBy::Year => 10_000 - y,
        GroupBy::Month => (10_000 - y) * 12 + (12 - m),
        _ => (10_000 - y) * 372 + (12 - m) * 31 + (31 - d),
    }
}

fn calendar_label(g: GroupBy, (y, m, _): (u32, u32, u32), ms: i64) -> String {
    match g {
        GroupBy::Year => y.to_string(),
        GroupBy::Month => format!("{} {y}", crate::i18n::t(MONTHS[(m as usize - 1).min(11)])),
        // (the day alone, in the system's own short date: a split on the space of the full date-time would cut "17 Nov 2026" to "17")
        _ => format::date(ms),
    }
}

/// Where opening an entry goes: a folder always opens here, as it did, and an archive goes wherever Settings says (a tab, a
/// window, the other pane, or here). Pure.
fn archive_destination(choice: crate::settings::ArchiveOpen, is_dir: bool) -> crate::settings::ArchiveOpen {
    if is_dir { crate::settings::ArchiveOpen::Here } else { choice }
}

/// A name split where an ellipsis may cut it: the part before the extension and the extension (with its dot), which stays whole.
/// A folder, a name without an extension, a name that is only an extension, a long "extension" (a dot in a sentence) and a
/// right-to-left name are not split. Pure.
fn split_for_ellipsis(name: &str, is_dir: bool) -> (&str, &str) {
    if is_dir || crate::rtl::has_rtl(name) {
        return (name, "");
    }
    match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 && !name[i..].contains(' ') => (&name[..i], &name[i..]),
        _ => (name, ""),
    }
}

/// Which file extensions a folder view hides when displaying or renaming entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ExtDisplay {
    pub show: bool,
    pub hide_shortcuts: bool,
}

impl ExtDisplay {
    pub(crate) fn from_settings(s: &crate::settings::Settings) -> Self {
        Self { show: s.show_extensions, hide_shortcuts: s.hide_shortcut_extensions }
    }

    /// Whether a file's non-empty extension `ext` (with or without a leading dot) is hidden.
    pub(crate) fn hides(self, ext: &str) -> bool {
        !ext.is_empty() && (!self.show || (self.hide_shortcuts && rf_core::rename::is_shortcut_ext(ext)))
    }
}

/// What every tile of one frame of the grid shares (see `FolderView::grid_cell`).
struct GridCellCtx {
    hover_select: bool,
    p: Palette,
    tile_w: Pixels,
    row_h: Pixels,
    thumb_px: u32,
    style: GridStyle,
    visual_px: Pixels,
    ext: ExtDisplay,
    renamed: Option<(Arc<str>, Arc<str>)>,
    /// The fill of a hovered tile: with Settings → "Alternating row colors" it depends on the tile's line (see `list_line`).
    hover: Hsla,
    /// The marks of a compared split tab (Shift+F2).
    compare_marks: Option<std::rc::Rc<rf_core::panecompare::Marks>>,
    /// The time of the frame with the "Recent changes heatmap" on (see `heat_fill`), None with it off.
    heat_now: Option<i64>,
    /// A screen reader is connected: only then do the cells make what it announces after the name (see `a11y_item_description`).
    a11y: bool,
}

/// The shaded box behind every other line of the List with Settings → "Alternating row colors", as high as the tiles of the line.
fn list_stripe(p: &Palette, row_h: Pixels) -> Div {
    div().absolute().h(row_h - px(4.)).rounded(theme::RADIUS_SM).bg(p.stripe())
}

/// For a line of the List (`striped`: it is one of the shaded lines): whether it gets the stripe and the fill of its hovered tiles.
/// A hovered tile is as dark as a hovered tile of a shaded line, on either line: the plain hover was the stripe's own shade, and a
/// hovered tile on a plain line looked like a shaded one.
fn list_line(p: &Palette, alternating: bool, striped: bool) -> (bool, Hsla) {
    match (alternating, striped) {
        (false, _) => (false, p.hover),
        // (the tile's `hover` over the line's stripe)
        (true, true) => (true, p.hover),
        (true, false) => (false, p.stripe_hover()),
    }
}

/// The "Recent changes heatmap" scale: an item's age in minutes and its colour there, as hue in degrees, saturation and lightness.
/// Measured off One Commander 3.108's own "Color File Age" badges (its default saturation 200 and lightness 190 of 240): red
/// now, yellow at a day, green by three weeks, turquoise at a month, blue at six months, lilac at a year, and from about eight
/// months on paler and greyer the older it is. Between two marks the colour moves evenly on a logarithmic scale of the age; past
/// the last one it stays. (The first version of this scale put twenty days at 92°, so everything from two days to three weeks
/// was the same yellow-green.)
const HEAT_SCALE: [(f32, f32, f32, f32); 15] = [
    (0., 0., 0.83, 0.79),
    (70., 20., 0.83, 0.79),
    (1440., 52., 0.83, 0.79),
    (3. * 1440., 70., 0.83, 0.79),
    (20. * 1440., 162., 0.83, 0.79),
    (31. * 1440., 181., 0.83, 0.79),
    (60. * 1440., 190., 0.83, 0.79),
    (90. * 1440., 198., 0.83, 0.79),
    (180. * 1440., 225., 0.83, 0.79),
    (245. * 1440., 236., 0.81, 0.84),
    (300. * 1440., 244., 0.78, 0.87),
    (365. * 1440., 254., 0.80, 0.91),
    (2. * 365. * 1440., 264., 0.64, 0.91),
    (3. * 365. * 1440., 269., 0.45, 0.92),
    (10. * 365. * 1440., 275., 0.25, 0.92),
];

/// Hue (degrees), saturation and lightness for an age in minutes (see [`HEAT_SCALE`]).
fn heat_color(minutes: f32) -> (f32, f32, f32) {
    let at = |m: f32| (1. + m).ln();
    let x = at(minutes.max(0.));
    for w in HEAT_SCALE.windows(2) {
        let ((m0, h0, s0, l0), (m1, h1, s1, l1)) = (w[0], w[1]);
        if minutes <= m1 {
            let t = ((x - at(m0)) / (at(m1) - at(m0))).clamp(0., 1.);
            return (h0 + (h1 - h0) * t, s0 + (s1 - s0) * t, l0 + (l1 - l0) * t);
        }
    }
    let (_, h, s, l) = HEAT_SCALE[HEAT_SCALE.len() - 1];
    (h, s, l)
}

/// The age in minutes of an item that changed at `changed_ms`, None for an unknown date; a date in the future (a clock that was
/// ahead) counts as just now.
fn heat_minutes(changed_ms: i64, now_ms: i64) -> Option<f32> {
    (changed_ms > 0).then(|| (now_ms - changed_ms).max(0) as f32 / 60_000.)
}

/// The tint of an item's box with the "Recent changes heatmap" on, for an item last modified or created at `changed_ms` (`now_ms`
/// is the time of the frame): the hue of [`HEAT_SCALE`], at one light strength for every age so that the names and the
/// selection read as before; what is years old is greyer, as its badge is.
pub(crate) fn heat_fill(changed_ms: i64, now_ms: i64, dark: bool) -> Option<Hsla> {
    let (h, s, _) = heat_color(heat_minutes(changed_ms, now_ms)?);
    Some(hsla(h / 360., s, if dark { 0.6 } else { 0.55 }, if dark { 0.22 } else { 0.2 }))
}

/// How the age column's badge is drawn: its fill, its text and, on glass, its edge.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HeatBadge {
    fill: Hsla,
    text: Hsla,
    edge: Option<Hsla>,
}

/// The age column's badge for an item that changed at `changed_ms`: the hue of [`HEAT_SCALE`] in every theme, as that is what
/// tells the age, with its lightness made for the theme. Light: One Commander's own opaque pastel with dark text. Dark: the same
/// hue deeper with light text, as a pastel badge stood out of a dark list like a sticker; what is years old gets darker and greyer
/// there as it gets paler and greyer in light. Glass (`liquid`): see-through, with an edge of its own hue, as the other controls
/// on glass are.
fn heat_badge(changed_ms: i64, now_ms: i64, dark: bool, liquid: bool) -> Option<HeatBadge> {
    let (h, s, l) = heat_color(heat_minutes(changed_ms, now_ms)?);
    let (s, l) = if dark { (s * 0.78, 0.40 - (l - 0.79) * 0.8) } else { (s, l) };
    let alpha = if liquid { 0.72 } else { 1. };
    Some(HeatBadge {
        fill: hsla(h / 360., s, l, alpha),
        text: if dark { hsla(0., 0., 0.95, 1.) } else { rgb(0x1b2230).into() },
        edge: liquid.then(|| hsla(h / 360., s, if dark { 0.6 } else { 0.55 }, 0.55)),
    })
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// An entry's heatmap tint (see [`heat_fill`]): by the later of its modified and created times, as a downloaded or copied file
/// keeps the date it was modified at its source and only its creation tells when it arrived here.
fn entry_heat(e: &Entry, now: i64, dark: bool) -> Option<Hsla> {
    heat_fill(e.modified_ms.max(e.created_ms), now, dark)
}

/// One line of the GROUPED Grid (issue 130: "grouping is only drawn in the Details view"). The list draws lines of one height,
/// so the grouped Grid is made of slices one group header high: a header is one slice, a row of tiles spans `grid_slices().0`
/// of them, each slice showing its part of the row.
#[derive(Clone, Debug, PartialEq)]
enum GridUnit {
    Header(SharedString, usize),
    /// Part `part` of the row of tiles `start..start + len` (visible indices).
    Tiles { start: usize, len: usize, part: usize },
}

/// The grouped Grid's lines from the grouped rows: each group's items in rows of `cols` tiles of `slices` slices each. Also, for
/// every visible index, the line its row of tiles starts at.
/// [`FolderView::cell_hover`]'s count: the tile `vi` and over how many of its slices the pointer is told to be.
fn grid_hover_step(now: Option<(usize, u32)>, vi: usize, on: bool) -> Option<(usize, u32)> {
    match (on, now) {
        (true, Some((h, n))) if h == vi => Some((vi, n + 1)),
        (true, _) => Some((vi, 1)),
        (false, Some((h, n))) if h == vi => (n > 1).then(|| (vi, n - 1)),
        (false, other) => other,
    }
}

fn grid_units(rows: &[Row], cols: usize, slices: usize) -> (Vec<GridUnit>, Vec<usize>) {
    let (cols, slices) = (cols.max(1), slices.max(1));
    let (mut units, mut first_of_vi) = (Vec::new(), Vec::new());
    let flush = |units: &mut Vec<GridUnit>, first_of_vi: &mut Vec<usize>, start: usize, end: usize| {
        let mut s = start;
        while s < end {
            let len = cols.min(end - s);
            let first = units.len();
            first_of_vi.extend(std::iter::repeat_n(first, len));
            units.extend((0..slices).map(|part| GridUnit::Tiles { start: s, len, part }));
            s += len;
        }
    };
    let mut run: Option<(usize, usize)> = None;
    for r in rows {
        match r {
            Row::Header(label, n) => {
                if let Some((a, b)) = run.take() {
                    flush(&mut units, &mut first_of_vi, a, b);
                }
                units.push(GridUnit::Header(label.clone(), *n));
            }
            Row::Item(vi) => {
                run = Some(match run {
                    Some((a, _)) => (a, vi + 1),
                    None => (*vi, vi + 1),
                });
            }
        }
    }
    if let Some((a, b)) = run {
        flush(&mut units, &mut first_of_vi, a, b);
    }
    (units, first_of_vi)
}

/// A line of the details list when grouping is on.
#[derive(Clone)]
enum Row {
    Header(SharedString, usize),
    Item(usize),
}

/// Folded groups keep their count but have no item rows. Never select the next group's files (issue 2353).
fn group_span(rows: &[Row], label: &str) -> Option<(usize, usize)> {
    let header = rows.iter().position(|row| matches!(row, Row::Header(name, _) if name.as_ref() == label))?;
    match &rows[header..] {
        [Row::Header(_, count), Row::Item(first), ..] if *count > 0 => Some((*first, first + count - 1)),
        _ => None,
    }
}

/// A name's group under Group by › Name: its first letter as a capital. "i" is "İ" only in Turkish, where "ı" is "I" (issue 1372:
/// "india.vhdx" went under "İ" in every language). Pure.
fn name_initial(c: char, turkish: bool) -> String {
    match (c, turkish) {
        ('i', true) => "İ".into(),
        ('ı', true) => "I".into(),
        _ => c.to_uppercase().collect(),
    }
}

/// A file's size group: the ranks Explorer's "Group by › Size" has. Its limits are inclusive
/// upwards (1 MB, 128 MB and 1 GB exactly stay in the group below) and 4 GB has a group of its
/// own (issue 1372).
fn size_group(size: u64) -> (u32, &'static str) {
    match size {
        0 => (1, "Boş"),
        s if s < 16 * 1024 => (2, "Çok küçük (< 16 KB)"),
        s if s <= 1024 * 1024 => (3, "Küçük (≤ 1 MB)"),
        s if s <= 128 * 1024 * 1024 => (4, "Orta (≤ 128 MB)"),
        s if s <= 1024 * 1024 * 1024 => (5, "Büyük (≤ 1 GB)"),
        s if s <= 4 * 1024 * 1024 * 1024 => (6, "Çok büyük (≤ 4 GB)"),
        _ => (7, "Devasa (> 4 GB)"),
    }
}

/// The groups of a list, each once: a group is told apart by its order number and its label.
struct GroupTable {
    groups: Vec<(u32, std::borrow::Cow<'static, str>)>,
    by_rank: std::collections::HashMap<u32, Vec<u32>>,
}

impl GroupTable {
    /// The index of the group `(rank, label)`. When the rank alone tells the group (`unique`) the label is made only for the first
    /// entry of it: a list of 100,000 files has a few dozen days, not 100,000 labels.
    fn id(&mut self, rank: u32, unique: bool, label: impl FnOnce() -> std::borrow::Cow<'static, str>) -> u32 {
        if let Some(ids) = self.by_rank.get(&rank) {
            if unique {
                return ids[0];
            }
            let label = label();
            if let Some(&id) = ids.iter().find(|&&id| self.groups[id as usize].1 == label) {
                return id;
            }
            return self.push(rank, label);
        }
        self.push(rank, label())
    }

    fn push(&mut self, rank: u32, label: std::borrow::Cow<'static, str>) -> u32 {
        let id = self.groups.len() as u32;
        self.groups.push((rank, label));
        self.by_rank.entry(rank).or_default().push(id);
        id
    }
}

/// The group (an index into `table`) of an entry for the keys the entry alone gives.
fn group_id(g: GroupBy, e: &Entry, ctx: &DayCtx, table: &mut GroupTable) -> u32 {
    use std::borrow::Cow::{Borrowed, Owned};
    let day = |table: &mut GroupTable, ms| {
        let (rank, label) = relative_day_in(ms, ctx);
        table.id(rank, true, || Borrowed(label))
    };
    match g {
        GroupBy::None | GroupBy::Tag | GroupBy::Folder | GroupBy::Property => table.id(0, true, || Borrowed("")),
        GroupBy::Created => day(table, e.created_ms),
        GroupBy::Modified => day(table, e.modified_ms),
        GroupBy::Year | GroupBy::Month | GroupBy::Day => match calendar_parts(ctx, e.modified_ms) {
            Some(parts) => table.id(calendar_rank(g, parts), true, || Owned(calendar_label(g, parts, e.modified_ms))),
            None => table.id(u32::MAX, true, || Borrowed("Bilinmiyor")),
        },
        GroupBy::Type => {
            if e.is_dir() { table.id(0, true, || Borrowed("Klasörler")) } else { table.id(1, false, || Owned(icons::type_label(e))) }
        }
        GroupBy::Size => {
            if e.is_dir() {
                return table.id(0, true, || Borrowed("Klasörler"));
            }
            let (rank, label) = size_group(e.size);
            table.id(rank, true, || Borrowed(label))
        }
        GroupBy::Name => {
            let c = e.name.chars().next().unwrap_or('#');
            if c.is_alphabetic() {
                table.id(1, false, || Owned(name_initial(c, crate::i18n::is_tr())))
            } else {
                table.id(0, true, || Borrowed("#"))
            }
        }
    }
}

#[derive(Default)]
struct NameTargets {
    icon: Option<Bounds<Pixels>>,
    label: Option<Bounds<Pixels>>,
}

impl NameTargets {
    fn touches(&self, area: Bounds<Pixels>) -> bool {
        self.icon.is_some_and(|b| b.intersects(&area)) || self.label.is_some_and(|b| b.intersects(&area))
    }
}

struct Marquee {
    start: Point<Pixels>,
    cur: Point<Pixels>,
    base: HashSet<u32>,
    /// Ctrl was held: the items under the box flip against `base` instead of joining it, so a box over selected items takes them
    /// off, as in Explorer (issue 4633).
    toggle: bool,
}

/// The selection a box gives: the items under it (`band`) join `base`, or with Ctrl (`toggle`) flip against it (issue 4633).
fn marquee_selection(base: &HashSet<u32>, band: HashSet<u32>, toggle: bool) -> HashSet<u32> {
    if toggle { base.symmetric_difference(&band).copied().collect() } else { base.union(&band).copied().collect() }
}

/// The pitch the list itself lays its lines out at, from its measured contents height over `lines` lines. The list puts
/// line i at i times its height in whole device pixels, so at 125 % a 210 px grid row stands 209.6 px from the next and
/// the nominal height drifted by 0.4 px a row: a box over the last of 750 rows selected rows above it (issue 5105, as
/// issue 807 for Details). A measured pitch far from the nominal height is a stale measure from another view and the
/// nominal height stands.
fn marquee_pitch(contents_h: Option<f32>, lines: usize, nominal: f32) -> f32 {
    contents_h.map(|h| h / lines.max(1) as f32).filter(|h| *h > 1.0 && (*h - nominal).abs() <= 1.0).unwrap_or(nominal)
}

#[cfg(test)]
mod marquee_ctrl_tests {
    use super::{marquee_pitch, marquee_selection};
    use std::collections::HashSet;

    #[test]
    fn a_ctrl_box_over_selected_items_takes_them_off() {
        let base: HashSet<u32> = [1, 2, 3, 4].into();
        let band: HashSet<u32> = [3, 4, 5].into();
        assert_eq!(marquee_selection(&base, band.clone(), true), [1, 2, 5].into());
        assert_eq!(marquee_selection(&base, band, false), [1, 2, 3, 4, 5].into(), "without Ctrl the box adds");
        assert_eq!(marquee_selection(&base, HashSet::new(), true), base, "a box over nothing changes nothing");
    }

    #[test]
    fn the_grid_box_uses_the_list_pitch_at_125_percent() {
        // 3000 tiles in 4 columns at 125 %: 750 rows of a nominal 210 px stand 262 device px apart, 209.6 px here
        let pitch = marquee_pitch(Some(750.0 * 209.6), 750, 210.0);
        assert!((pitch - 209.6).abs() < 0.01);
        assert_eq!((749.0 * pitch / pitch) as usize, 749, "a box over the last row names the last row");
        assert_eq!(marquee_pitch(None, 750, 210.0), 210.0, "no measure yet: the nominal height");
        assert_eq!(marquee_pitch(Some(750.0 * 30.0), 750, 210.0), 210.0, "a stale measure from Details is refused");
    }
}

pub enum FolderEvent {
    OpenInNewTab(Location),
    /// A new tab for the folder, with the item of that name selected once it is listed ("Open file location" with Ctrl).
    OpenInNewTabSelecting(Location, String),
    /// Open a folder in a new tab without switching to it, whatever the "switch to new tabs" setting says.
    OpenInBackgroundTab(Location),
    /// Open a folder in a new tab and switch to it, whatever that setting says.
    OpenInFrontTab(Location),
    /// Open the workspace's sidebar context menu for a Home drive card.
    SidebarMenu(PathBuf),
    BulkRename(Vec<PathBuf>),
    AddToShelf(Vec<PathBuf>),
    /// Dual pane: copy/move the items into the other pane's folder.
    ToOtherPane(rf_win::fileops::Transfer, Vec<PathBuf>),
    /// Dual pane: show a folder in the other pane.
    OpenInOtherPane(Location),
    /// Dual pane: show an archive in the second pane, splitting the tab for it when it has one pane (discussion 3003).
    OpenArchiveInOtherPane(Location),
    OpenInNewWindow(Location),
    /// Space toggles the user's chosen previewer for the focused item.
    QuickLook,
    /// Esc closes the DirectLook window even when Space belongs to QuickLook (issue 1929).
    CloseDirectLook,
    /// Escape with nothing of the list's own to undo (no rename, no DirectLook): an Open / Save dialog closes on it (issue 389).
    Escape,
    /// Browsing into a protected archive: (archive, the given password was wrong).
    NeedPassword(PathBuf, bool),
    /// An SFTP server's listing waits for the user: its key to trust, or a password (issue 1379).
    SftpQuestion(rf_win::sftp::Question),
    /// Open/Save dialog: files were opened (double click, Enter): they are the answer.
    Picked(Vec<PathBuf>),
    /// Open/Save dialog: text was pasted over the list (a copied path or name): it belongs in the file name box (issue 3832).
    PickerText(String),
    /// Settings → "Typing filters this folder": a letter typed in the list opens the filter bar with it (issue 106).
    StartFilter(String),
    /// Typing in the list with "Typing in a folder" set to the search box: the first letters, for the box.
    StartSearch(String),
}

/// What a screen reader says after an item's name: what it is, its size and when it changed ("JPEG image, 2.1 MB, 3/12/2026").
/// `dir_size` is a folder's measured size, when there is one; a folder with none says nothing of size.
fn a11y_item_description(e: &rf_core::Entry, dir_size: Option<&str>) -> String {
    let size = if e.is_dir() { dir_size.map(str::to_string) } else { Some(format::size(e.size)) };
    join_description(&[Some(icons::type_label(e)), size, Some(format::datetime(e.modified_ms))])
}

/// The parts that are there and not empty, joined with commas.
fn join_description(parts: &[Option<String>]) -> String {
    parts.iter().flatten().filter(|s| !s.is_empty()).map(String::as_str).collect::<Vec<_>>().join(", ")
}

/// Details columns shown right now (see `FolderView::visible_cols`).
#[derive(Clone, Copy)]
struct Cols {
    modified: bool,
    /// The heatmap's age column (see `heat_column`).
    modified_age: bool,
    created: bool,
    kind: bool,
    size: bool,
    tags: bool,
    git: bool,
    sync: bool,
    /// commit message, author, date, hash
    commit: [bool; 4],
}

/// The widths the Details columns after Name are drawn at (see `FolderView::drawn_widths`).
struct DrawnWidths {
    /// as `FolderView::col_widths`
    cols: [f32; 12],
    /// the Type column's (Location in results from several folders)
    kind: Pixels,
    /// the property columns', in their order
    props: Vec<f32>,
    /// the column the pane's right edge cuts through (by its place in `cols`), drawn without its resize handle
    cut: Option<usize>,
}

/// The heatmap's age column's index for the column drag (see `col_widths`).
const AGE_COL: usize = 11;
/// The Name column's index for the column drag (the other columns are 0..12, see `col_widths`).
const NAME_COL: usize = 12;
/// The Location column's index for the column drag: in search results it stands where the Type column stands in a folder, but it
/// keeps a width of its own (`ColumnPrefs::location_width`, issue 2417).
const LOCATION_COL: usize = 13;

/// With the heatmap on and its style "column", Details shows the age as a coloured badge in a column of its own instead of
/// tinting every row (issue 352 asked for the date column coloured by age, as One Commander's "Color File Age"); the other
/// views keep the tint, they have no columns to put it in.
fn heat_column(s: &crate::settings::Settings) -> bool {
    s.heatmap && s.heatmap_style == crate::settings::HeatStyle::Column
}

/// The Location column's width now: the drag in progress wins, then the width the user dragged it to, then the automatic share of
/// the free width. Pure.
fn location_width_now(live: Option<f32>, stored: u16, automatic: f32) -> f32 {
    live.or_else(|| (stored > 0).then(|| f32::from(stored))).unwrap_or(automatic)
}

/// The Location column's fitted width: the widest folder path shown plus the cell padding and a little air, kept inside the range
/// its divider can be dragged to (issue 3738). Pure.
fn location_fit_width(widest: f32) -> u16 {
    (widest + 16. + 12.).round().clamp(70., 1000.) as u16
}

/// Drag payload of a details-header column edge.
#[derive(Clone)]
struct ColumnResize;
struct ColumnGhost;
/// A Details column header in the hand, to be put in another place (Explorer moves a column by dragging its header; asked on
/// Discord: "Is it possible to reorder the columns?").
#[derive(Clone, Copy)]
struct ColumnMove(ColKey);

/// The Details columns after Name that can be put in another order. (Name stays first: it stands still while the others scroll.)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColKey {
    Tags,
    Git,
    Sync,
    GitMessage,
    GitAuthor,
    GitDate,
    GitHash,
    ModifiedAge,
    Modified,
    Created,
    Kind,
    Size,
}

impl ColKey {
    /// The order they always stood in.
    pub(crate) const DEFAULT: [ColKey; 12] = [
        ColKey::Tags,
        ColKey::Git,
        ColKey::Sync,
        ColKey::GitMessage,
        ColKey::GitAuthor,
        ColKey::GitDate,
        ColKey::GitHash,
        ColKey::ModifiedAge,
        ColKey::Modified,
        ColKey::Created,
        ColKey::Kind,
        ColKey::Size,
    ];

    /// The name the order is saved under.
    pub(crate) fn name(self) -> &'static str {
        match self {
            ColKey::Tags => "tags",
            ColKey::Git => "git",
            ColKey::Sync => "sync",
            ColKey::GitMessage => "git_message",
            ColKey::GitAuthor => "git_author",
            ColKey::GitDate => "git_date",
            ColKey::GitHash => "git_hash",
            ColKey::ModifiedAge => "modified_age",
            ColKey::Modified => "modified",
            ColKey::Created => "created",
            ColKey::Kind => "type",
            ColKey::Size => "size",
        }
    }

    fn of_name(name: &str) -> Option<ColKey> {
        ColKey::DEFAULT.into_iter().find(|k| k.name() == name)
    }

    /// The commit column `i` (message, author, date, hash).
    fn commit(i: usize) -> ColKey {
        [ColKey::GitMessage, ColKey::GitAuthor, ColKey::GitDate, ColKey::GitHash][i.min(3)]
    }
}

/// The order the columns stand in: the saved names first (unknown ones and repeats skipped), then every column they do not name, in
/// its default place. Pure.
pub(crate) fn col_order(saved: &[String]) -> Vec<ColKey> {
    let mut out: Vec<ColKey> = Vec::with_capacity(ColKey::DEFAULT.len());
    for k in saved.iter().filter_map(|n| ColKey::of_name(n)) {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    // A saved layout from before the age column still keeps it next to the date.
    if !out.contains(&ColKey::ModifiedAge) && let Some(i) = out.iter().position(|k| *k == ColKey::Modified) {
        out.insert(i, ColKey::ModifiedAge);
    }
    for k in ColKey::DEFAULT {
        if !out.contains(&k) {
            out.push(k);
        }
    }
    out
}

/// The order after the column `from` was dropped on the column `to`: it takes `to`'s place, and `to` and those between move one
/// place towards where `from` was (as Explorer moves a header). Pure.
pub(crate) fn col_moved(order: &[ColKey], from: ColKey, to: ColKey) -> Vec<ColKey> {
    let mut v = order.to_vec();
    let (Some(a), Some(b)) = (v.iter().position(|k| *k == from), v.iter().position(|k| *k == to)) else { return v };
    let k = v.remove(a);
    v.insert(b, k);
    v
}

/// `widths` (columns side by side from 0) with the one that `edge` cuts through narrowed to its part before the edge.
fn cut_at(widths: &[f32], edge: f32) -> Vec<f32> {
    let mut left = 0.;
    widths
        .iter()
        .map(|&w| {
            let before = edge - left;
            left += w;
            if before > 0. && before < w { before } else { w }
        })
        .collect()
}

/// Cells (or header cells) in the order of `order`; a column without a cell here (switched off, or not shown here) is skipped.
fn in_col_order(order: &[ColKey], mut cells: Vec<(ColKey, AnyElement)>) -> Vec<AnyElement> {
    let mut out = Vec::with_capacity(cells.len());
    for k in order {
        if let Some(i) = cells.iter().position(|(c, _)| c == k) {
            out.push(cells.swap_remove(i).1);
        }
    }
    out
}

#[cfg(test)]
mod name_group_tests {
    use super::name_initial;

    /// Issue 1372: grouped by name, "india.vhdx" went under "İ" in every language. The dotted capital is Turkish only; the dotless
    /// "ı" is a Turkish letter whose capital is "I".
    #[test]
    fn the_dotted_capital_i_is_turkish_only() {
        assert_eq!(name_initial('i', false), "I");
        assert_eq!(name_initial('I', false), "I");
        assert_eq!(name_initial('i', true), "İ");
        assert_eq!(name_initial('ı', true), "I");
        assert_eq!(name_initial('ñ', false), "Ñ");
    }
}

#[cfg(test)]
mod size_group_tests {
    use super::size_group;

    /// Issue 1372: Explorer keeps 1 MB, 128 MB and 1 GB exactly in the group below, and has a
    /// "Gigantic (> 4 GB)" group after "Huge"; 16 KB exactly is already "Small" in both.
    #[test]
    fn the_exact_limits_stay_in_the_group_below() {
        const KB: u64 = 1024;
        const MB: u64 = 1024 * KB;
        const GB: u64 = 1024 * MB;
        assert_eq!(size_group(0).0, 1);
        assert_eq!(size_group(16 * KB - 1).0, 2);
        assert_eq!(size_group(16 * KB).0, 3);
        assert_eq!(size_group(MB).0, 3);
        assert_eq!(size_group(MB + 1).0, 4);
        assert_eq!(size_group(128 * MB).0, 4);
        assert_eq!(size_group(128 * MB + 1).0, 5);
        assert_eq!(size_group(GB).0, 5);
        assert_eq!(size_group(GB + 1).0, 6);
        assert_eq!(size_group(4 * GB).0, 6);
        assert_eq!(size_group(4 * GB + 1).0, 7);
    }
}

#[cfg(test)]
mod col_order_tests {
    use super::{ColKey, col_moved, col_order};

    #[test]
    fn the_saved_order_comes_first_and_the_rest_keep_their_places() {
        assert_eq!(col_order(&[]), ColKey::DEFAULT.to_vec());
        let saved: Vec<String> = ["size", "type", "nonsense", "size"].iter().map(|s| s.to_string()).collect();
        let o = col_order(&saved);
        assert_eq!(&o[..2], &[ColKey::Size, ColKey::Kind]);
        assert_eq!(o.len(), ColKey::DEFAULT.len(), "every column once");
        assert_eq!(o[2], ColKey::Tags, "then the default order");
    }

    #[test]
    fn a_saved_layout_without_age_puts_it_before_the_modified_date() {
        let saved = ["type".to_string(), "modified".to_string(), "size".to_string()];
        let order = col_order(&saved);
        assert_eq!(&order[..4], &[ColKey::Kind, ColKey::ModifiedAge, ColKey::Modified, ColKey::Size]);
    }

    #[test]
    fn a_dropped_header_takes_the_place_of_the_one_it_was_dropped_on() {
        let o = [ColKey::Modified, ColKey::Created, ColKey::Kind, ColKey::Size];
        // Name, Size, Type, Date modified (the Discord wish)
        assert_eq!(col_moved(&o, ColKey::Size, ColKey::Modified), vec![ColKey::Size, ColKey::Modified, ColKey::Created, ColKey::Kind]);
        assert_eq!(col_moved(&o, ColKey::Modified, ColKey::Size), vec![ColKey::Created, ColKey::Kind, ColKey::Size, ColKey::Modified]);
        assert_eq!(col_moved(&o, ColKey::Kind, ColKey::Kind), o.to_vec(), "on itself: nothing");
    }

    #[test]
    fn a_column_the_edge_cuts_through_is_drawn_as_wide_as_what_shows_of_it() {
        // Date modified 150, Type 120, Size 100; the pane shows 200 px of them: Type is cut 50 px in, Size not reached
        assert_eq!(super::cut_at(&[150., 120., 100.], 200.), vec![150., 50., 100.]);
        // scrolled 60 px to the right: the edge is 260 px in
        assert_eq!(super::cut_at(&[150., 120., 100.], 260.), vec![150., 110., 100.]);
        // on a column's end, or past them all: nothing is cut
        assert_eq!(super::cut_at(&[150., 120., 100.], 270.), vec![150., 120., 100.]);
        assert_eq!(super::cut_at(&[150., 120., 100.], 500.), vec![150., 120., 100.]);
        assert_eq!(super::cut_at(&[], 100.), Vec::<f32>::new());
    }
}
/// The Details list's sideways scrollbar thumb in the hand.
struct SidewaysDrag;
impl Render for ColumnGhost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Quick Look is showing (Esc closes it instead of clearing the selection).
pub static QUICK_LOOK_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Filter + sort + grouping result, computable on any thread.
struct View {
    visible: Vec<u32>,
    /// Every entry in sort order (filter applied after): a filter change reuses it, no sort.
    sorted: Arc<Vec<u32>>,
    rows: Vec<Row>,
    row_of_vi: Vec<usize>,
    /// What it was computed with (discarded if the user changed any of these meanwhile).
    spec: (Filter, SortSpec, GroupBy, SortThen),
    len: usize,
}

fn compute_view(entries: &[Entry], filter: &Filter, sort: SortSpec, then: SortThen, group: GroupBy, extra: Extra) -> View {
    compute_view_ranked(entries, filter, sort, then, group, extra, None)
}

/// [`compute_view`] for the sort keys that sort by a rank made beforehand (tag, path: see
/// `sort_ext`). Without the ranks the view is sorted by name and says so in its `spec` (it is
/// then not taken for the view of the wanted sort).
fn compute_view_ranked(entries: &[Entry], filter: &Filter, sort: SortSpec, then: SortThen, group: GroupBy, extra: Extra, ranks: Option<&[u32]>) -> View {
    let mut all: Vec<u32> = (0..entries.len() as u32).collect();
    let sort = if sort.key.needs_ranks() && ranks.is_none() { SortSpec { key: SortKey::Name, ..sort } } else { sort };
    match ranks {
        Some(r) => sort.sort_indices_ranked(entries, r, &mut all),
        None => sort.sort_indices_then(&then, entries, &mut all),
    }
    view_from_sorted(entries, Arc::new(all), filter, sort, then, group, extra)
}

/// A folder's entries after the watcher's changes (see `apply_patch`).
struct EntryPatch {
    /// The entries that stayed, in their old order, then the new and changed ones.
    fresh: Vec<Entry>,
    /// The new index of each old entry (`u32::MAX`: it is gone or changed).
    remap: Vec<u32>,
    /// How many of `fresh` are old entries.
    kept: usize,
    /// The rank each changed entry had, by its folded name (only when the old ranks are given).
    gone_ranks: std::collections::HashMap<String, u32>,
}

/// `s` as Windows compares names: lower case. A name that has an upper case or a non-ASCII letter is made in `buf`, which the
/// caller keeps, so a pass over 100,000 names allocates nothing for the ASCII ones.
fn folded<'a>(s: &'a str, buf: &'a mut String) -> &'a str {
    if s.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) {
        return s;
    }
    if s.is_ascii() {
        buf.clear();
        buf.push_str(s);
        buf.make_ascii_lowercase();
    } else {
        *buf = s.to_lowercase();
    }
    buf
}

/// The entries of a folder with the watcher's `found` applied: each changed name with what is there now (None: gone).
fn patch_entries(old: &[Entry], found: Vec<(String, Option<Entry>)>, old_ranks: Option<&[u32]>) -> EntryPatch {
    let mut buf = String::new();
    // (Windows names ignore case: a rename that only changes case reports the old spelling)
    let mut gone: HashSet<String> = found.iter().map(|(n, _)| folded(n, &mut buf).to_string()).collect();
    gone.extend(found.iter().filter_map(|(_, e)| e.as_ref()).map(|e| folded(&e.name, &mut buf).to_string()));
    // A watcher burst changes a few names. Looking each of 100,000 names up in a hash set took more than comparing it with those few:
    // an ASCII name is compared without case and without a copy; only a name with other letters is folded first.
    let few: Option<Vec<&str>> = (gone.len() <= 8).then(|| gone.iter().map(String::as_str).collect());
    let mut gone_ranks: std::collections::HashMap<String, u32> = std::collections::HashMap::new();
    let mut remap = vec![u32::MAX; old.len()];
    let mut fresh = Vec::with_capacity(old.len() + found.len());
    for (i, e) in old.iter().enumerate() {
        let is_gone = match &few {
            Some(few) if e.name.is_ascii() => few.iter().any(|g| g.eq_ignore_ascii_case(&e.name)),
            Some(few) => {
                let name = folded(&e.name, &mut buf);
                few.iter().any(|&g| g == name)
            }
            None => gone.contains(folded(&e.name, &mut buf)),
        };
        if is_gone {
            if let Some(r) = old_ranks {
                gone_ranks.insert(folded(&e.name, &mut buf).to_string(), r[i]);
            }
            continue;
        }
        remap[i] = fresh.len() as u32;
        fresh.push(e.clone());
    }
    let kept = fresh.len();
    let mut added = HashSet::new();
    for e in found.into_iter().filter_map(|(_, e)| e) {
        if added.insert(e.name.clone()) {
            fresh.push(e);
        }
    }
    EntryPatch { fresh, remap, kept, gone_ranks }
}

/// Entries from which a new sort is made off the interface thread (the listing streams in and sorts at the end from the same
/// count, see `apply`).
const SORT_OFF_THREAD_FROM: usize = 20_000;

/// Whether a sort of `len` entries is made on a background thread. Not when the order needs more than the entries (ranks of a tag or
/// path sort, a grouping by tag, folder or property column): those are made with the view's own state.
fn sorts_off_thread(len: usize, group: GroupBy, sort: SortSpec) -> bool {
    len >= SORT_OFF_THREAD_FROM && !group.needs_extra() && !sort.key.needs_ranks()
}

/// [`sorts_off_thread`] for a click on a sort header: never while the listing still streams in. A batch that lands meanwhile changes
/// the entry count, so the finished background order could not be installed and the same sort would be made again on the interface
/// thread, after a wasted clone and a wasted sort. A sort during a load is made once, here, as before it moved off the thread.
fn sort_click_off_thread(loading: bool, len: usize, group: GroupBy, sort: SortSpec) -> bool {
    !loading && sorts_off_thread(len, group, sort)
}

/// Whether the order or the groups read the entries' sizes (which measured folder sizes change while the list stays).
fn sort_reads_size(sort: SortSpec, then: SortThen, group: GroupBy) -> bool {
    sort.key == SortKey::Size || group == GroupBy::Size || then.to_list().iter().any(|&(k, _)| k == SortKey::Size)
}

/// The group of an entry (by its index) for the keys the entry alone can't give: its tag, its
/// folder. Without it such a grouping puts everything in one nameless group.
type Extra<'a> = Option<&'a dyn Fn(u32) -> (u32, String)>;

/// [`compute_view`] from entries already in sort order: filtering only (typing in the filter
/// box of a 100,000-file folder costs a pass over the names, not a sort per keystroke).
fn view_from_sorted(entries: &[Entry], sorted: Arc<Vec<u32>>, filter: &Filter, sort: SortSpec, then: SortThen, group: GroupBy, extra: Extra) -> View {
    let mut v: Vec<u32> = sorted.iter().copied().filter(|&i| filter.accepts(&entries[i as usize])).collect();
    let mut rows = Vec::new();
    let mut row_of_vi = Vec::new();
    if group != GroupBy::None {
        let ctx = DayCtx::new(chrono::Local::now());
        let mut table = GroupTable { groups: Vec::new(), by_rank: Default::default() };
        // the group of every visible entry, in `v`'s order
        let ids: Vec<u32> = v
            .iter()
            .map(|&i| match extra {
                Some(f) if group.needs_extra() => {
                    let (rank, label) = f(i);
                    table.id(rank, false, || label.into())
                }
                _ => group_id(group, &entries[i as usize], &ctx, &mut table),
            })
            .collect();
        // The groups in their order (sorting the few groups, not the entries); groups that compare equal take the same place.
        let mut order: Vec<u32> = (0..table.groups.len() as u32).collect();
        let cmp = |a: &(u32, std::borrow::Cow<'static, str>), b: &(u32, std::borrow::Cow<'static, str>)| {
            if group == GroupBy::Name {
                // The headers follow the language's order (issue 1372): "É" sits by "E" and "Ñ" after
                // "N", where the key's String would put every accented initial after "Z".
                a.0.cmp(&b.0).then_with(|| rf_win::collate::compare_strs(&a.1, &b.1))
            } else {
                a.cmp(b)
            }
        };
        order.sort_by(|&a, &b| cmp(&table.groups[a as usize], &table.groups[b as usize]));
        let mut place = vec![0usize; order.len()];
        let mut places = 0;
        for (k, &g) in order.iter().enumerate() {
            if k > 0 && cmp(&table.groups[order[k - 1] as usize], &table.groups[g as usize]) != std::cmp::Ordering::Equal {
                places += 1;
            }
            place[g as usize] = places;
        }
        // stable (keeps the sort order inside each group): a counting sort by the group's place
        let mut start = vec![0usize; places + 2];
        for &g in &ids {
            start[place[g as usize] + 1] += 1;
        }
        for k in 1..start.len() {
            start[k] += start[k - 1];
        }
        let mut grouped = vec![0u32; v.len()];
        let mut group_of = vec![0u32; v.len()];
        for (&i, &g) in v.iter().zip(&ids) {
            let at = &mut start[place[g as usize]];
            grouped[*at] = i;
            group_of[*at] = g;
            *at += 1;
        }
        v = grouped;
        let mut current: Option<u32> = None;
        let mut header_ix = 0;
        row_of_vi = Vec::with_capacity(v.len());
        for (vi, &g) in group_of.iter().enumerate() {
            if current != Some(g) {
                current = Some(g);
                header_ix = rows.len();
                rows.push(Row::Header(table.groups[g as usize].1.to_string().into(), 0));
            }
            if let Row::Header(_, n) = &mut rows[header_ix] {
                *n += 1;
            }
            row_of_vi.push(rows.len());
            rows.push(Row::Item(vi));
        }
    }
    View { visible: v, sorted, rows, row_of_vi, spec: (filter.clone(), sort, group, then), len: entries.len() }
}

enum Msg {
    Batch(Vec<Entry>),
    /// Final sorted view computed on the listing thread (keeps big sorts off the UI thread).
    View(View),
    /// Search hits: entries plus their parent folders.
    Hits(Vec<Entry>, Vec<Arc<std::path::Path>>),
    /// Shell folder items (a phone, Network…): entries plus what the shell knows about each.
    Shell(Vec<Entry>, Vec<rf_win::shellfolder::ShellChild>),
    /// The last list of a slow shell folder (Network), shown while it is listed again: items the new listing does not find go once it
    /// has ended (issue 468).
    ShellKept(Vec<Entry>, Vec<rf_win::shellfolder::ShellChild>),
    /// The shell's own name for the folder being listed.
    ShellName(String),
    /// The shell folders above the open one, outermost first (name, parsing name), for the address bar.
    ShellTrail(Vec<(String, String)>),
    /// What a search is doing now, shown while it runs (issue 67: the steps are shown, so a slow search is understood).
    Stage(SearchStage),
    /// Where new items of the library being listed go (its file, the folder): known once the library is read, which the places do not
    /// do for a sidebar that shows no libraries.
    LibrarySave(PathBuf, PathBuf),
    Done(Result<usize, String>),
}

/// The step a search is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SearchStage {
    /// rustyfiles' own name index.
    Index,
    /// Windows Search (names and contents) is asked.
    Windows,
    /// Windows Search did not answer: the disk is walked instead.
    WindowsSilent,
    /// The disk is walked (no index covers the folder).
    Walk,
}

impl SearchStage {
    pub(crate) fn text(self) -> &'static str {
        match self {
            SearchStage::Index => crate::t!("Dizinde aranıyor…"),
            SearchStage::Windows => crate::t!("Windows Search'e soruluyor…"),
            SearchStage::WindowsSilent => crate::t!("Windows Search cevap vermedi, disk taranıyor…"),
            SearchStage::Walk => crate::t!("Disk taranıyor…"),
        }
    }
}

/// A folder's size in the Size column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirSize {
    /// Being measured: bytes counted so far.
    Partial(u64),
    Done(rf_win::foldersize::FolderSize),
    /// Sizes from Everything, which does not know this one (and the disk is not walked for it unless asked: "Calculate size" is
    /// offered again).
    Unknown,
}

impl From<rf_win::foldersize::SizeState> for DirSize {
    fn from(s: rf_win::foldersize::SizeState) -> Self {
        match s {
            rf_win::foldersize::SizeState::Partial(b) => DirSize::Partial(b),
            // a size remembered from the last run stands in until the new measurement ends; the
            // fresh value then replaces it without any marking
            rf_win::foldersize::SizeState::Provisional(s) | rf_win::foldersize::SizeState::Done(s) => DirSize::Done(s),
        }
    }
}

impl DirSize {
    /// "…" until something is counted, then the running total with "…", then the size.
    pub(crate) fn text(self, on_disk: bool) -> String {
        match self {
            DirSize::Partial(0) => "…".into(),
            DirSize::Partial(b) => format!("{}…", format::size(b)),
            DirSize::Done(s) => format::size(Self::bytes(s, on_disk)),
            DirSize::Unknown => String::new(),
        }
    }

    /// [`Self::text`] for the Size column, `None` where nothing is known (the column then offers "Calculate size").
    pub(crate) fn shown(self, on_disk: bool) -> Option<String> {
        (self != DirSize::Unknown).then(|| self.text(on_disk))
    }

    fn measured_text(self, on_disk: bool) -> Option<String> {
        match self {
            DirSize::Partial(_) | DirSize::Unknown => None,
            DirSize::Done(size) => Some(format::size(Self::bytes(size, on_disk))),
        }
    }

    /// The size to show and sort by; without a known cluster size the logical size stands in.
    fn bytes(s: rf_win::foldersize::FolderSize, on_disk: bool) -> u64 {
        if on_disk { s.allocated.unwrap_or(s.bytes) } else { s.bytes }
    }
}

#[cfg(test)]
mod folder_tooltip_size_tests {
    use super::{DirSize, hover_wants_size, tip_size_text};
    use rf_core::format;

    fn done(bytes: u64, allocated: u64) -> DirSize {
        DirSize::Done(rf_win::foldersize::FolderSize { bytes, allocated: Some(allocated), ..Default::default() })
    }

    #[test]
    fn hover_card_without_hover_sizes_shows_finished_sizes_only() {
        assert_eq!(tip_size_text(None, false, false), None);
        assert_eq!(tip_size_text(Some(DirSize::Partial(0)), false, false), None);
        assert_eq!(tip_size_text(Some(DirSize::Partial(5000)), false, false), None);
        assert_eq!(tip_size_text(Some(DirSize::Unknown), false, false), None);
        assert_eq!(tip_size_text(Some(done(1000, 4096)), false, false), Some(format::size(1000)));
        assert_eq!(tip_size_text(Some(done(1000, 4096)), true, false), Some(format::size(4096)));
    }

    #[test]
    fn hover_card_with_hover_sizes_always_has_a_size_line() {
        let calculating = Some(crate::i18n::t("Boyut hesaplanıyor…").to_string());
        // the card just opened, the walk just started, or Everything did not know it: "Calculating size…"
        assert_eq!(tip_size_text(None, false, true), calculating);
        assert_eq!(tip_size_text(Some(DirSize::Partial(0)), false, true), calculating);
        assert_eq!(tip_size_text(Some(DirSize::Unknown), false, true), calculating);
        // the running total, as the Size column shows it
        assert_eq!(tip_size_text(Some(DirSize::Partial(5000)), false, true), Some(format!("{}…", format::size(5000))));
        assert_eq!(tip_size_text(Some(done(1000, 4096)), false, true), Some(format::size(1000)));
        assert_eq!(tip_size_text(Some(done(1000, 4096)), true, true), Some(format::size(4096)));
    }

    #[test]
    fn hover_measures_folders_the_link_would() {
        assert!(hover_wants_size(None));
        assert!(hover_wants_size(Some(DirSize::Unknown)));
        assert!(!hover_wants_size(Some(DirSize::Partial(0))));
        assert!(!hover_wants_size(Some(DirSize::Partial(5000))));
        assert!(!hover_wants_size(Some(done(1000, 4096))));
    }

    #[test]
    fn hover_measuring_is_off_until_asked_for() {
        assert!(!crate::settings::Settings::default().folder_size_on_hover);
    }

    #[test]
    fn folder_tooltip_uses_completed_sizes_only() {
        assert_eq!(DirSize::Partial(1024).measured_text(false), None);
        let known = DirSize::Done(rf_win::foldersize::FolderSize { bytes: 1000, allocated: Some(4096), ..Default::default() });
        assert_eq!(known.measured_text(false), Some(format::size(1000)));
        assert_eq!(known.measured_text(true), Some(format::size(4096)));
    }
}

/// The visible indices an extending move selects, anchor to the item it stopped on (either way round).
fn extend_range(anchor: usize, to: usize) -> std::ops::RangeInclusive<usize> {
    if anchor <= to {
        anchor..=to
    } else {
        to..=anchor
    }
}

/// Selects `visible[from..=to]` (either way round) in place of everything else, and gives back the index the keyboard is left on.
fn select_between(selected: &mut HashSet<u32>, visible: &[u32], from: usize, to: usize) -> usize {
    selected.clear();
    add_between(selected, visible, from, to)
}

/// Adds `visible[from..=to]` (either way round) to what is selected: Ctrl+Shift and a click, as in Explorer (issue 1227: a second
/// run of files beside the first). Gives back the index the keyboard is left on.
fn add_between(selected: &mut HashSet<u32>, visible: &[u32], from: usize, to: usize) -> usize {
    let last = visible.len().saturating_sub(1);
    for vi in extend_range(from, to).take_while(|&vi| vi < visible.len()) {
        selected.insert(visible[vi]);
    }
    to.min(last)
}

/// Where a place in the old shown order stands in the new one: with its file when that file is still shown and at the same
/// place when it is not. Issue 2130: a sort or a filter moved the selected file and left the keyboard at its old place. When
/// that place was the last one Down had nowhere to go while Up still moved.
fn remapped_place(at: Option<(usize, Option<u32>)>, visible: &[u32]) -> Option<usize> {
    let (index, entry) = at?;
    let last = visible.len().checked_sub(1)?;
    Some(entry.and_then(|ei| visible.iter().position(|&i| i == ei)).unwrap_or_else(|| index.min(last)))
}

#[derive(Debug, PartialEq, Eq)]
enum FilterEnter {
    SelectFirst,
    OpenFirst(u32),
    OpenSelected(u32),
}

impl FilterEnter {
    /// Selecting alone keeps the filter active; opening ends the session.
    fn opens(&self) -> bool {
        matches!(self, Self::OpenFirst(_) | Self::OpenSelected(_))
    }
}

/// Enter ignores a previous selection unless the arrows selected a single visible result.
fn filter_enter_target(visible: &[u32], selected: &HashSet<u32>, arrow_used: bool, opens_on_single_click: impl FnOnce(u32) -> bool) -> Option<FilterEnter> {
    let &first = visible.first()?;
    if arrow_used && selected.len() == 1 {
        if let Some(ei) = selected.iter().next().copied().filter(|ei| visible.contains(ei)) {
            return Some(FilterEnter::OpenSelected(ei));
        }
    }
    Some(if opens_on_single_click(first) { FilterEnter::OpenFirst(first) } else { FilterEnter::SelectFirst })
}

/// Issue 2180: the hand shows only where one click opens the item. Home only (issue 3544) is
/// double click in folder views, so no hand there.
fn hand_cursor(pref: crate::settings::ClickPref, is_dir: bool) -> bool {
    match pref {
        crate::settings::ClickPref::Never | crate::settings::ClickPref::Home => false,
        crate::settings::ClickPref::Folders => is_dir,
        crate::settings::ClickPref::Always => true,
    }
}

/// Whether a folder tile on Home opens on one click (issue 3544): every choice but Never,
/// Home included, while folder views follow `hand_cursor`.
fn home_tile_opens_on_single_click(pref: crate::settings::ClickPref) -> bool {
    !matches!(pref, crate::settings::ClickPref::Never)
}

pub struct FolderView {
    pub history: History,
    /// Set by the workspace while this view is one of two panes.
    pub(crate) dual: bool,
    /// Set by the workspace while the two panes of this view's tab are compared (Shift+F2).
    pub(crate) compare: Option<compare::CompareLink>,
    /// Set by the workspace: this is the pane that owns the settings page's glass lens (the focused pane, when it shows Settings). The
    /// other pane of a split tab that shows Settings too keeps the flat selection fill, so two panes never fight over one lens slot.
    pub(crate) lens_owner: bool,
    /// (library file, default save folder) of the library being shown (paste/new item target).
    pub(crate) library_save: Option<(PathBuf, PathBuf)>,
    places: Entity<Places>,
    pub(crate) images: Entity<ImageCache>,
    pub view_mode: ViewMode,
    grid_cols: usize,
    /// Rows per column of the List filled column by column (issue 170), as drawn last; 0 when the folder is not shown so.
    list_rows: usize,
    /// The last frame showed an unfinished download's file (`.hdpart`) with its progress: the next one is drawn soon after.
    parts_shown: std::cell::Cell<bool>,
    part_tick: bool,
    /// The List filled column by column: each column's left edge and width as drawn last (content coordinates).
    list_cols: Vec<(f32, f32)>,
    /// The column widths measured from the names, and what they were measured for (see `list_column_widths`).
    list_widths: Option<(u64, Vec<f32>)>,
    /// The List's Size stop (Settings' `list_item_width`, read when the List is drawn) and the width of its items that follows from it.
    list_size: u8,
    list_tile_w: f32,
    /// The longest name's width in the List, and what it was measured for (see `list_fit_width`).
    list_fit: Option<(u64, f32)>,
    /// Index into GRID_SIZES.
    grid_size: u8,
    /// The height of one line of a tile's name as drawn last (`tile_name_line`): it grows with the text size, and the tiles with it.
    name_line: f32,
    /// Index into ROW_SIZES (Details row height), the "Size" slider in Details.
    row_size: u8,
    /// Column resize in progress: (column, mouse x at start, width at start), live widths.
    col_drag: Option<(usize, f32, f32)>,
    col_live: Option<[f32; 12]>,
    /// While the heatmap's age column shows, a redraw every 30 seconds, so that "5 min" does not stay "5 min".
    age_refresh: Option<Task<()>>,
    /// The grouped Grid's lines and, per visible index, the line its row of tiles starts at; with what they were made for (rows,
    /// visible items, columns, slices per row).
    grid_units: std::rc::Rc<(Vec<GridUnit>, Vec<usize>)>,
    grid_units_for: (usize, usize, usize, usize),
    /// The Photos layout (`photos.rs`) and what it was made for: the listing's generation, the width and the target height in
    /// px, and how many picture shapes were known.
    photo_layout: Option<(PhotoKey, std::rc::Rc<photos::Layout>)>,
    /// The listing's generation: it changes with every new view (sort, filter, grouping, entries), which the Photos layout follows.
    view_gen: u64,
    /// The shape (width / height) of each picture whose thumbnail has been seen, by name (a soft reload renumbers the entries); and
    /// how many changed since the layout was made. A picture not seen yet is laid out as a square.
    photo_aspects: HashMap<Arc<str>, f32>,
    photo_aspect_gen: u32,
    /// The Month grouping was put on by the Photos layout (so leaving it takes it off again; one the user chose stays).
    photo_group: bool,
    /// The user turned grouping off in Photos (issue 3848): entering Photos again must not put Month back.
    /// Kept in the remembered layout, so a new tab and the next start keep the choice too.
    photo_group_off: bool,
    /// The Name column's width while a divider is dragged (`NAME_COL`), before it is saved.
    name_live: Option<f32>,
    /// The Location column's width while its divider is dragged (`LOCATION_COL`), before it is saved.
    location_live: Option<f32>,
    /// How far the Details columns after Name are scrolled sideways, px (issues 342, 372: the columns that do not fit the pane are
    /// scrolled to, with the Name column standing still, rather than left out). Kept within `sideways_most` where it is used.
    h_off: f32,
    /// The sideways bar: its track's left edge and width (measured where it is drawn) and where in the thumb the pointer took it.
    hbar_track: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
    hbar_grab: std::rc::Rc<std::cell::Cell<f32>>,
    /// At the start of a column drag: the Name column's width and the room left over at the right end.
    drag_room: (f32, f32),
    /// The columns dragged since the last save, one bit each: only these get a stored width (the others stay automatic).
    col_dragged: u16,
    col_save_gen: u64,
    /// What the automatic columns measure in this listing, and what that measurement was made for (`auto_cols.rs`).
    auto_cols: auto_cols::AutoCols,
    auto_key: Option<auto_cols::Key>,
    pub(crate) grid_style: GridStyle,
    content_width: Pixels,
    /// The list's height at its last paint (the convert ring is kept inside it, `convert_ring::fit_center`).
    content_height: Pixels,
    /// The window's size at the list's last paint (the convert ring is kept inside the window).
    viewport: Size<Pixels>,
    /// Where the item area starts on screen (the probe's corner): the Column view's band is drawn from there (issue 263).
    content_origin: Point<Pixels>,
    pub(crate) entries: Vec<Entry>,
    /// Search mode only: parent folder of each entry (aligned with `entries`).
    parents: Vec<Arc<std::path::Path>>,
    /// Tag view only: the paths the open tag listing was made from, so a tag change elsewhere reloads it (tail of PR #470).
    tag_paths: Vec<PathBuf>,
    /// Shell folders only: what the shell knows about each entry (aligned with `entries`).
    pub(crate) shell_items: Vec<rf_win::shellfolder::ShellChild>,
    /// Parsing names of the items shown from a kept list that the listing now running has not found again (Msg::ShellKept).
    shell_kept: std::collections::HashSet<String>,
    /// Shell folders only: the shell's name for the folder (when the location carries none).
    shell_title: Option<String>,
    /// [`Msg::ShellTrail`]: the folders above a shell folder (a phone's storage, DCIM...) for the address bar's segments.
    pub(crate) shell_trail: Vec<(String, String)>,
    /// The step of the search under way (`Msg::Stage`), cleared when it is done.
    pub(crate) search_stage: Option<SearchStage>,
    pub(crate) visible: Vec<u32>,
    /// The entries in sort order, for the sort and the entries generation it was made with.
    sorted_cache: Option<(SortSpec, u64, Arc<Vec<u32>>)>,
    /// Changes whenever `entries` do (cache key of `sorted_cache`).
    entries_gen: u64,
    /// The sort of a big folder made off the interface thread (see `rebuild_after_sort`) and the number it was started under: a
    /// result is used only while nothing else has started or installed a view since.
    view_task: Option<Task<()>>,
    view_job: u64,
    /// Entries when the grouped view was last rebuilt during a listing (see `apply`).
    grouped_at: usize,
    /// Whether any entry is a cloud file, for the entries generation it was worked out for (the
    /// Sync column; asked several times per frame).
    cloud_cache: std::cell::Cell<Option<(u64, bool)>>,
    pub sort: SortSpec,
    /// The columns after `sort.key` in a sort by several (Shift+click on headers, Details). Empty
    /// for the menu's sorts and a plain click. Whoever changes it drops `sorted_cache`: the cache
    /// is keyed by `sort` alone.
    pub sort_then: SortThen,
    pub group: GroupBy,
    /// Labels of the groups folded away (their header stays; a click on it toggles).
    collapsed: HashSet<String>,
    /// Tagged paths → (order, name) of their first tag, as of the last grouping by tag.
    tag_snap: Arc<std::collections::HashMap<PathBuf, (u32, String)>>,
    /// The folders of this listing that have Windows tags (from their `desktop.ini`), with the first of them: what Group by Tag uses
    /// for a folder without a tag of rustyfiles' own (issue 655). Read off the UI thread when grouping by tag.
    win_tags: Arc<std::collections::HashMap<PathBuf, String>>,
    /// Details rows (headers + items) when grouping; empty = identity with `visible`.
    rows: Vec<Row>,
    /// visible index → row index (grouping only).
    row_of_vi: Vec<usize>,
    pub filter: Filter,
    pub(crate) selected: HashSet<u32>,
    /// Columns for Windows properties: nothing is allocated or started until one is chosen.
    props: prop_cols::PropState,
    /// Combined duration of selected media files for the status bar.
    sel_dur: sel_duration::SelDurationState,
    /// Ranks for a sort by tag or path (see `sort_ext`); empty and idle for every other key.
    sortx: sort_ext::SortxState,
    cursor: Option<usize>,
    anchor: Option<usize>,
    /// The cursor was moved with Ctrl+arrows and no selection change has happened since: the focus outline may rest on an
    /// unselected item and `cursor_entry()` follows it (see `move_focus`). Cleared by every other selection change.
    focus_walk: bool,
    /// The keyboard is on the ".." row (Settings → `parent_row`): Up from the first item, or a click on it, put it there. It counts
    /// only while no item is selected or has the cursor (see `parent_row_focused`), so any click or move onto an item ends it.
    parent_focus: bool,
    /// The height of the ".." row drawn above the list in this frame (zero without it): the selection box is drawn that much lower,
    /// where the list's own rows begin (`render_marquee`).
    parent_row_h: Pixels,
    /// Settings → `tc_keys` is on (set at every paint): with no item marked, the commands act on the item under the cursor, as in
    /// Total Commander, and the arrow keys move the cursor and leave the marks alone.
    pub(crate) tc_on: bool,
    /// Settings → `tc_arrows_unmark` (set at every paint with `tc_on`): with Total Commander's keys, a move of the cursor without
    /// Ctrl takes the marks off.
    tc_unmark: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub load_ms: Option<u128>,
    cancel: Arc<AtomicBool>,
    generation: u64,
    /// Bumped on every navigation; a late watcher for an old folder is discarded.
    watch_gen: u64,
    load_started: Instant,
    _load_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    // Inactive tabs leave the element tree, but their settings scroll position lives with the pane.
    settings_scroll: ScrollHandle,
    /// A wheel click's auto-scroll while it runs (see [`FolderView::begin_autoscroll`]).
    autoscroll: Option<AutoScroll>,
    /// A drag held near the list's top or bottom edge: the scroll's speed (pixels a frame, negative up) and when a drag event
    /// last said so. See [`FolderView::drag_near_edge`].
    drag_edge: Option<(f32, Instant)>,
    /// The convert ring while files are dragged over this list (see [`FolderView::ring_drag_move`]).
    ring: crate::convert_ring::RingState,
    /// The Details columns this folder was given in it (see [`FolderView::col_prefs`]); `None`: those of Settings.
    own_cols: Option<crate::settings::ColumnPrefs>,
    pub focus: FocusHandle,
    /// Re-select this name after the next load (e.g. after going up a level).
    reselect: Option<String>,
    /// `reselect` names an item just renamed: it is given up if the user has gone on to another item meanwhile (`apply_reselect`).
    reselect_renamed: bool,
    /// A file typed into the address field (Explorer opens it): selected and opened once its folder is listed (`apply_reselect`).
    open_after_load: Option<PathBuf>,
    /// The List filled column by column scrolls sideways to this item once its columns are laid out for the folder now shown: a
    /// Back put back only the up-and-down place, and in a folder wider than the window it landed at the first column (issue 1276).
    list_reveal: Option<String>,
    /// A rename that is under way: the item's name on disk until now, and the name it is getting. Its row shows the NEW name from
    /// the moment the rename box closes. WHY (the old name flashed for a moment after the rename box closed): the rename itself is done off this thread and the list learns of it from the folder's watcher, so for a
    /// moment the row had nothing but the entry's old name to show. Taken away when the listing no longer holds the old name
    /// (the rename landed) or the rename did not happen.
    renamed: Option<(Arc<str>, Arc<str>)>,
    /// Start inline rename on `reselect` once it appears (new folder flow).
    rename_after_load: bool,
    /// Show the item menu on `reselect` once it is selected, in this window (a right-click in another column of the columns
    /// layout, issue 183).
    menu_after_load: Option<AnyWindowHandle>,
    /// Show the folder's own menu (nothing selected) once this folder is listed, in this window: a right-click on the empty space
    /// of another column of the columns layout (issue 1306).
    bg_menu_after_load: Option<(PathBuf, AnyWindowHandle)>,
    /// Items that just arrived (a paste): selected as they show up in the list, until all are
    /// there or the deadline passes (the watcher can lag behind the copy).
    reselect_many: Option<(Vec<String>, Instant)>,
    /// Begin inline rename on the next render (needs a Window).
    pending_rename: bool,
    /// Shown by the Open/Save dialog: opening a file picks it instead.
    picking: bool,
    /// A recent item of the Home page pressed with the left button, and where: moved far enough, it is dragged out (`drag_paths_out`).
    home_press: Option<(PathBuf, Point<Pixels>)>,
    /// Where the right button went down on an item of the details or grid list: a move from there starts a drag with the right button
    /// (dropped on Explorer or the desktop, Windows asks Copy here / Move here), a release without one opens the menu (issue 557: the
    /// menu opened on the press, so a right-button drag never started). The columns layout still opens it on the press.
    /// With the entry it was on.
    right_press: Option<(Point<Pixels>, u32)>,
    /// The item of Home's recent list that a click selected: shown in the preview pane, given to the menu (issue 440).
    home_selected: Option<PathBuf>,
    /// Home's tiles that a click can select, group by group as drawn, for the arrow keys (issue 2072); set by `render_home`.
    home_groups: Vec<HomeGroup>,
    /// Where the arrow keys left `home_selected` (group, tile): the same folder can be on Home twice (pinned and recent).
    home_at: Option<(usize, usize)>,
    /// The same as `home_at` in the terms the tiles are drawn in: (the section's `HomeGroup::kind`, the tile in it). A tile is told by
    /// it, not by its path, so that a folder that is on Home twice (a drive and its recent entry) lights up, and is scrolled to, once.
    /// Only the keys set it (a click clears it: the path alone says what was clicked).
    home_tile: Option<(u8, usize)>,
    /// Home's scrolling page, tracked so that the scrollbar can show and follow where it is, and so that an arrow key can bring the
    /// selected tile into view.
    home_scroll: ScrollHandle,
    /// An arrow key moved the Home selection and its tile is not yet brought into view: `Some(true)` when the tile is in the first row
    /// of the first group (then the page goes to its very top, so the section title shows too). `home_reveal_probe` acts on it.
    home_reveal: Option<bool>,
    /// How tall the selected tile was when last drawn: PageUp and PageDown count the rows of a page with it.
    home_tile_h: f32,
    /// Home's Recent filters: created within (any / a day / a week / a month) and size bucket.
    recent_when: RecentWhen,
    recent_size: RecentSize,
    /// The Recent feed's order: as Windows keeps it, or by size either way.
    recent_sort: RecentSort,
    /// The Recent rows ticked for "Remove from list" (only the list, never the file on disk).
    recent_selected: HashSet<PathBuf>,
    /// A checkbox took the press of this row: its click must not open the item under it.
    recent_chk_at: Option<Instant>,
    /// Ctrl and the wheel turned so far toward the next size step (a touchpad turns in small pixel steps).
    zoom_acc: f32,
    /// A touchpad pinch's scale turned so far toward the next size step (issue 2858); kept separate from `zoom_acc` so a
    /// pinch does not inherit half a wheel step.
    pinch_acc: f32,
    /// The mouse went down on an item's name (set by the name label, read by the row).
    name_hit: bool,
    /// The press was on an item's icon (set by the icon before the row hears the press).
    icon_hit: bool,
    /// The press was on the text of one of the row's other cells (its date, type, size…; set by `held_text`).
    text_hit: bool,
    /// Explorer's "click the name of the selected item again": (entry, serial) armed until the
    /// double-click time passes without a second click or a drag.
    slow_click: Option<(u32, u64)>,
    slow_click_serial: u64,
    /// Settings → "Select on hover": the entry under the pointer and its serial, selected once the pointer has rested on it.
    hover_pick: Option<(u32, u64)>,
    /// The item currently under the pointer for delayed Windows media-property lookup.
    hover_detail_target: Option<(PathBuf, u64)>,
    /// The folder whose measurement its hover card started (`hover_card_opened`): stopped with the card, unless it finished.
    hover_walk: Option<PathBuf>,
    hover_detail_serial: u64,
    /// The grouped Grid's tile under the pointer, and over how many of its slices (`grid_slices`: a row is drawn as several slices, each
    /// a clipped copy of the whole row, so the pointer is over one copy of a tile at a time and a hover style lit only that slice's
    /// strip of it, issue 157). The tile's fill follows this instead.
    grid_hover: Option<(usize, u32)>,
    /// The last click on an item in a column beside the list's own (`pick_in_column`), for the second click of a double click.
    col_pick: Option<ColPick>,
    /// The scroll position of the column a click was made in, for the list that takes that column's place (`pick_in_column`).
    col_carry: Option<Pixels>,
    /// Back or Up into a folder with nothing to select in it: the folder and where its list stood, applied once it is listed.
    place_back: Option<(PathBuf, Pixels)>,
    /// Folder activated in Column view by clicking its empty space: skip the automatic selection of item 0 once it loads (issue 857).
    col_no_autoselect: Option<PathBuf>,
    /// Where the list stood in the folders left lately (a Discord report, 2026-11-28: "When you navigate back up from a subfolder ...
    /// the window does not return to the folder; instead, it jumps to the bottom or to the top"). Back and Up give it back to the
    /// folder they return to (`col_carry`), so the list is where it was, with the folder one came out of selected in it.
    scroll_memory: Vec<(PathBuf, Pixels)>,
    /// With it, in the Details layout: the row that was selected in those folders and how far below the list's top it stood. Back
    /// puts that row exactly there again (`place_row`), whatever moved in between: sorted by size, the folder sizes measured again
    /// after the return reorder the rows, and the pixel place alone then showed other folders (a user on Discord, 2026-12-05).
    row_memory: Vec<(PathBuf, String, Pixels)>,
    /// And the groups folded in them (issue 4828). `fold_back` carries what Back or Up returns to past `load`, whose layout step
    /// opens every group.
    fold_memory: fold_memory::FoldMemory,
    fold_back: Option<(PathBuf, GroupBy, HashSet<String>)>,
    /// The row of `row_memory` the folder being returned to puts back in its place, once it is listed (see `apply_reselect`).
    place_row: Option<(String, Pixels)>,
    /// The row Back put back in its place (`place_row`): later size re-sorts keep it there while it is on the screen, selected or
    /// not (`size_resort_anchor`). Gone at the next listing.
    back_row: Option<String>,
    /// The item `reselect` names is brought to the middle of the list (Back or Up to a folder whose place is not remembered), not
    /// only just into view: at the very edge it looked like a jump to the top or the bottom.
    center_reselect: bool,
    /// What the first click of a possible double click was made on (`completes_double`).
    first_click: Option<FirstClick>,
    /// Counts the listings shown (every `load`): a click belongs to the listing it was made in.
    load_serial: u64,
    /// Entries of an in-flight background refresh (swapped in atomically when complete).
    soft_pending: Option<Vec<Entry>>,
    /// When Space opened Quick Look (a long press closes it again on release).
    space_hold: Option<Instant>,
    /// When the current soft reload (watcher) started (for the live trace).
    soft_started: Instant,
    _watch: Option<rf_win::watch::DirWatch>,
    _watch_task: Option<Task<()>>,
    pub renaming: Option<(u32, RenameInput)>,
    /// Several items renamed in place at once (`multi_rename.rs`); `renaming` is then the leading item's box.
    pub(crate) multi: Option<crate::multi_rename::Multi>,
    /// The last place asked about by `folder_sizes_here`, and whether it is on the network.
    net_place: std::cell::RefCell<Option<(PathBuf, bool)>>,
    recycle: Option<Entity<crate::recycle_view::RecycleView>>,
    /// Keeps the tab drawing while the bin changes (the command bar over the bin reads its selection and its listing: `bin_view`).
    _bin_sub: Option<Subscription>,
    /// The disk usage page of this tab (kept while the tab stays on that folder).
    disk_usage: Option<Entity<crate::disk_usage::DiskUsageView>>,
    /// HyperDownload's page, while this view shows it.
    pub(crate) downloads: Option<Entity<crate::downloads_view::DownloadsView>>,
    /// Git status of the repository containing this folder (if any).
    pub git: Option<Arc<rf_win::git::GitStatus>>,
    /// Last commit per child of the current folder (commit columns), keyed by name.
    git_commits: Option<Arc<std::collections::HashMap<String, rf_win::git::Commit>>>,
    /// Columns view: listings of ancestor / next folders (sorted, filtered).
    column_cache: std::collections::HashMap<PathBuf, Arc<Vec<Entry>>>,
    /// What the side columns were listed with (the Open/Save window's type patterns, folders only, the sort): the cache is
    /// emptied when it changes (see `ensure_column`).
    column_spec: Option<(String, bool, SortSpec)>,
    column_reads: ColumnReads,
    /// Folder sizes for the Size column: clicked ("Boyutu hesapla") or all visible ones
    /// (Settings → "Calculate folder sizes").
    folder_sizes: std::collections::HashMap<PathBuf, DirSize>,
    /// Settings → Layout → "Adaptive": decide details/grid once this folder's listing is in.
    adaptive_pending: bool,
    pending_layout_properties: Option<(Option<String>, Option<String>)>,
    /// The view's first folder has been given its layout (with "sync layout" on, only that first one takes the shared layout).
    layout_seeded: bool,
    /// The folder the layout was last applied for: Columns stays on only while walking up and down from there (issue 254).
    layout_dir: Option<PathBuf>,
    /// Requested this frame; started together as one batch.
    size_queue: Vec<PathBuf>,
    size_batches: Vec<(Arc<rf_win::foldersize::SizeBatch>, Vec<PathBuf>)>,
    size_polling: bool,
    /// Folders whose size was asked for by hand ("Calculate size"): walked on the disk even with Everything's sizes on.
    pub(crate) size_walk_only: std::collections::HashSet<PathBuf>,
    col_scroll: ScrollHandle,
    /// The columns strip is to show its last column at the next frame its width is known (see `render_columns`).
    col_reveal: bool,
    /// The list width the strip was last revealed for.
    col_view_w: Pixels,
    col_key: Option<(PathBuf, Option<PathBuf>)>,
    /// The folder of the leftmost column, as last drawn (`column_ancestors`).
    col_root: Option<PathBuf>,
    /// Per-ancestor-column scroll handles, and which (dir, highlighted child) we already scrolled to.
    col_scrolls: std::collections::HashMap<PathBuf, UniformListScrollHandle>,
    col_scrolled: HashSet<(PathBuf, String)>,
    _git_task: Option<Task<()>>,
    /// The overlays other programs put on the current folder's icons (Google Drive, TortoiseGit, ...; `rf_win::overlays`): item name →
    /// picture index. Settings > "show_overlays".
    overlays: Option<Arc<std::collections::HashMap<Arc<str>, i32>>>,
    /// Set to stop the questions of a folder left (a slow handler's folder must not hold up the next one).
    overlay_cancel: Arc<AtomicBool>,
    /// The folder whose overlays are asked for (`None`: overlays off, or not a plain folder), the names already asked in it, the
    /// names drawn since and not asked yet, and the task asking them in turn.
    overlay_dir: Option<PathBuf>,
    overlay_asked: HashSet<Arc<str>>,
    overlay_want: Vec<Arc<str>>,
    _overlay_task: Option<Task<()>>,
    overlay_soon: Option<Task<()>>,
    /// When git status was last asked for, and a later ask waiting (changes coming in fast).
    git_last: Option<Instant>,
    /// The Git program (`Settings::git_path`) the status was read with.
    git_path: String,
    git_soon: Option<Task<()>>,
    /// Re-renders once a load has been running for a while (shows the "loading" placeholder).
    _slow_task: Option<Task<()>>,
    /// Where a left-button press started on a row (for drag-out detection).
    drag_origin: Option<RowPress>,
    /// Windows' own menu (Shift and a right click) is open over this list: the items' details cards are held back, as they are
    /// under our own menu (issue 310: the card of the item under the pointer stood behind that menu).
    pub(crate) native_menu: bool,
    /// Settings › "Prepare the menu ahead": the menu built while the pointer rested on an item, and the count that tells a rest
    /// that is still the latest (see `ctx_menu::menu_prefetch_hover`).
    pub(crate) prepared_menu: Option<crate::ctx_menu::PreparedMenu>,
    pub(crate) prefetch_serial: u64,
    /// The pointer has left the window and has not come back: the items' details cards are held back. WHY: the toolkit puts a
    /// tooltip away at the next mouse move it hears, and once the pointer is over another program's window it hears none, so the
    /// card of the last item stayed on the screen, over that program, until the pointer came back. A card whose delay was still running when the pointer left came up afterwards, the same way.
    pointer_away: bool,
    /// Rubber-band selection in list-content coordinates.
    marquee: Option<Marquee>,
    name_targets: HashMap<u32, NameTargets>,
    /// Where the selection box reaches now (window px, inside the list's area) and how far the pointer is past the area's top
    /// (negative) or bottom (positive) edge, which scrolls the list (`marquee_moved`).
    marquee_at: Point<Pixels>,
    marquee_over: f32,
    /// The list is being scrolled under a selection box (`marquee_scroll_step`).
    marquee_scrolling: bool,
    /// Type-to-select buffer and when it was last extended.
    typeahead: (String, Instant),
    _rename_sub: Option<Subscription>,
    /// Pending WinUI-style content transition armed on navigation and started when content arrives.
    pending_nav_anim: Option<crate::nav_anim::NavTransition>,
    /// Active WinUI-style content transition `(kind, unique_serial, started)`.
    nav_anim: Option<(crate::nav_anim::NavTransition, usize, Instant)>,
    nav_anim_serial: usize,
}

impl EventEmitter<FolderEvent> for FolderView {}

impl Focusable for FolderView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// Two seconds between requests in one view does not bound the number of slow
// git processes across views (#1944). Share only a running scan, never a cached result.
type ScanResult = Option<Arc<rf_win::git::GitStatus>>;
type ScanWaiters = HashMap<PathBuf, Vec<futures::channel::oneshot::Sender<ScanResult>>>;

struct RunningScan(PathBuf);

static SCANS: std::sync::LazyLock<std::sync::Mutex<ScanWaiters>> = std::sync::LazyLock::new(Default::default);

impl RunningScan {
    fn join(root: &Path) -> Result<Self, futures::channel::oneshot::Receiver<ScanResult>> {
        let mut scans = SCANS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(waiters) = scans.get_mut(root) {
            let (tx, rx) = futures::channel::oneshot::channel();
            waiters.retain(|w| !w.is_canceled());
            waiters.push(tx);
            return Err(rx);
        }
        scans.insert(root.to_owned(), Vec::new());
        Ok(Self(root.to_owned()))
    }

    fn finish(mut self, result: ScanResult) -> ScanResult {
        let waiters = SCANS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0).unwrap_or_default();
        self.0.clear();
        for w in waiters {
            let _ = w.send(result.clone());
        }
        result
    }
}

impl Drop for RunningScan {
    fn drop(&mut self) {
        // Also release waiters if the worker unwinds.
        if !self.0.as_os_str().is_empty() {
            SCANS.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0);
        }
    }
}

#[cfg(test)]
mod running_scan_tests {
    use super::RunningScan;
    use std::path::Path;
    use std::sync::Arc;

    #[test]
    fn concurrent_views_share_a_scan_and_a_later_refresh_starts_another() {
        let root = Path::new("scan-test-a");
        let first = RunningScan::join(root).ok().unwrap();
        let mut other = RunningScan::join(root).err().unwrap();
        let independent = RunningScan::join(Path::new("scan-test-b")).ok().unwrap();
        let result = Arc::new(rf_win::git::GitStatus::default());
        first.finish(Some(result.clone()));
        assert!(Arc::ptr_eq(&other.try_recv().unwrap().unwrap().unwrap(), &result));
        assert!(RunningScan::join(root).is_ok());
        drop(independent);
    }

    #[test]
    fn failed_or_abandoned_scans_release_waiters() {
        let root = Path::new("scan-test-c");
        let first = RunningScan::join(root).ok().unwrap();
        let mut other = RunningScan::join(root).err().unwrap();
        first.finish(None);
        assert!(other.try_recv().unwrap().unwrap().is_none());
        let next = RunningScan::join(root).ok().unwrap();
        let mut last = RunningScan::join(root).err().unwrap();
        drop(next);
        assert!(last.try_recv().is_err());
        assert!(RunningScan::join(root).is_ok());
    }
}

/// Whether F5 can list the place again through the soft swap (`swap_in`) and keep the selection, the
/// cursor and the scroll place (issue 3908). Only a plain folder: a search, a tag, a library, Home, the
/// bin and the other pages have their own reading, and inside an archive or on a remote place a failed
/// listing has a question or an error to show that the soft swap would swallow. A listing already under
/// way and a place showing an error take the hard load, as before.
fn refresh_keeps_place(location: &Location, loading: bool, has_error: bool) -> bool {
    !loading && !has_error && matches!(location, Location::Path(p) if !rf_win::ftp::is_remote(p) && !crate::archive_view::is_browsable_path(p))
}

/// Whether reading a pane again after a transfer takes the hard load: a server's folder that shows an error. The soft swap leaves
/// the error on the screen, over the list that is there again.
fn reread_is_hard(location: &Location, has_error: bool) -> bool {
    has_error && location.path().is_some_and(|p| rf_win::ftp::is_remote(p))
}

impl FolderView {
    pub fn new(location: Location, places: Entity<Places>, images: Entity<ImageCache>, cx: &mut Context<Self>) -> Self {
        cx.observe(&places, |_, _, cx| cx.notify()).detach();
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        // a tag given or taken: the groups by tag follow
        cx.observe_global::<crate::tags::Tags>(|this, cx| {
            // (a sort by tag makes its ranks again; any other key: one comparison)
            this.sortx_tags_changed(cx);
            if let Location::Tag(id) = this.location().clone() {
                let now = cx.global::<crate::tags::Tags>().0.paths_with(id);
                if now != this.tag_paths {
                    this.load(cx);
                    return;
                }
            }
            if this.group == GroupBy::Tag {
                this.refresh_tag_snap(cx);
                this.rebuild_visible();
            }
            cx.notify();
        })
        .detach();
        // the default sizes as this view last saw them: a change in Settings reaches the folder already open (issue 878)
        let mut default_sizes = {
            let s = cx.global::<crate::settings::Settings>();
            (s.default_row_size, s.default_grid_size)
        };
        // the folder order as this view last saw it: the switch in Settings reaches the folder
        // already open and every remembered layout (issue 2949: turning Folders first off
        // changed nothing, also after a restart, in a folder shown before)
        let mut folder_order = {
            let s = cx.global::<crate::settings::Settings>();
            (s.folders_first, !s.folders_first && s.files_first)
        };
        cx.observe_global::<crate::settings::Settings>(move |this, cx| {
            let s = cx.global::<crate::settings::Settings>();
            let sizes = (s.default_row_size, s.default_grid_size);
            let before = std::mem::replace(&mut default_sizes, sizes);
            if sizes != before {
                this.default_sizes_changed(before, sizes, cx);
            }
            let s = cx.global::<crate::settings::Settings>();
            let order = (s.folders_first, !s.folders_first && s.files_first);
            if std::mem::replace(&mut folder_order, order) != order {
                this.folder_order_changed(order, cx);
            }
            this.follow_settings_columns(cx);
            let s = cx.global::<crate::settings::Settings>();
            let (hidden, system, dot) = (s.show_hidden, s.show_system_files, !s.show_dot_files);
            if (this.filter.show_hidden, this.filter.show_system, this.filter.dot_hidden) != (hidden, system, dot) {
                this.filter.show_hidden = hidden;
                this.filter.show_system = system;
                this.filter.dot_hidden = dot;
                // (the side columns were listed with the old rules)
                this.invalidate_columns();
                this.rebuild_visible();
            }
            // folders show (and sort by) size on disk or the sum of their files, as set
            this.resort_for_sizes(cx);
            // turning a commit column on loads the commits
            if this.git.is_some() && this.git_commits.is_none() && this.commit_cols_on(cx) {
                this.refresh_git(cx);
            }
            // another Git program was chosen: what it says of this folder
            let git_path = &cx.global::<crate::settings::Settings>().git_path;
            if this.git_path != *git_path {
                this.git_path = git_path.clone();
                this.refresh_git(cx);
            }
            cx.notify();
        })
        .detach();
        let prefs = cx.global::<crate::settings::Settings>().clone();
        let mut this = Self {
            history: History::new(location),
            dual: false,
            compare: None,
            lens_owner: false,
            library_save: None,
            places,
            images,
            view_mode: match prefs.default_view {
                // Adaptive starts in details and switches once the listing shows a media folder
                crate::settings::DefaultView::Details | crate::settings::DefaultView::Adaptive => ViewMode::Details,
                crate::settings::DefaultView::Grid | crate::settings::DefaultView::List | crate::settings::DefaultView::Cards => ViewMode::Grid,
                crate::settings::DefaultView::Columns => ViewMode::Columns,
            },
            grid_cols: 1,
            list_rows: 0,
            parts_shown: std::cell::Cell::new(false),
            part_tick: false,
            list_cols: Vec::new(),
            list_widths: None,
            list_size: 1,
            list_tile_w: LIST_WIDTHS[1],
            list_fit: None,
            grid_size: DEFAULT_GRID_SIZE,
            name_line: TILE_NAME_LINE,
            row_size: DEFAULT_ROW_SIZE,
            col_drag: None,
            grid_units: Default::default(),
            grid_units_for: (0, 0, 0, 0),
            photo_layout: None,
            view_gen: 0,
            photo_aspects: HashMap::new(),
            photo_aspect_gen: 0,
            photo_group: false,
            photo_group_off: false,
            name_live: None,
            location_live: None,
            h_off: 0.,
            hbar_track: std::rc::Rc::new(std::cell::Cell::new((0., 0.))),
            hbar_grab: std::rc::Rc::new(std::cell::Cell::new(0.)),
            drag_room: (0., 0.),
            col_live: None,
            age_refresh: None,
            col_dragged: 0,
            col_save_gen: 0,
            auto_cols: Default::default(),
            auto_key: None,
            grid_style: GridStyle::Tiles,
            // the width last measured: a new tab drawn first at a made-up width laid Home's tiles out in other columns for one frame,
            // and they jumped to their size on the next (issue 607)
            content_width: LAST_CONTENT_WIDTH.with(|w| w.get()),
            content_height: px(0.),
            viewport: Size::default(),
            content_origin: Point::default(),
            entries: Vec::new(),
            sorted_cache: None,
            entries_gen: 0,
            view_task: None,
            view_job: 0,
            grouped_at: 0,
            cloud_cache: Default::default(),
            parents: Vec::new(),
            tag_paths: Vec::new(),
            shell_items: Vec::new(),
            shell_kept: std::collections::HashSet::new(),
            shell_title: None,
            shell_trail: Vec::new(),
            search_stage: None,
            visible: Vec::new(),
            sort: SortSpec {
                key: prefs.default_sort,
                dir: if prefs.default_sort_desc { SortDir::Desc } else { SortDir::Asc },
                dirs_first: prefs.folders_first,
                files_first: !prefs.folders_first && prefs.files_first,
            },
            sort_then: SortThen::from_list(prefs.default_sort, &prefs.default_sort_then),
            group: GroupBy::None,
            collapsed: HashSet::new(),
            tag_snap: Default::default(),
            win_tags: Default::default(),
            rows: Vec::new(),
            row_of_vi: Vec::new(),
            filter: Filter {
                show_hidden: prefs.show_hidden,
                show_system: prefs.show_system_files,
                dot_hidden: !prefs.show_dot_files,
                ..Filter::default()
            },
            selected: HashSet::new(),
            props: prop_cols::PropState::default(),
            sel_dur: sel_duration::SelDurationState::default(),
            sortx: Default::default(),
            cursor: None,
            anchor: None,
            focus_walk: false,
            parent_focus: false,
            parent_row_h: px(0.),
            tc_on: false,
            tc_unmark: false,
            loading: false,
            error: None,
            load_ms: None,
            cancel: Arc::new(AtomicBool::new(false)),
            generation: 0,
            watch_gen: 0,
            load_started: Instant::now(),
            _load_task: None,
            scroll: UniformListScrollHandle::new(),
            settings_scroll: ScrollHandle::new(),
            autoscroll: None,
            drag_edge: None,
            ring: Default::default(),
            own_cols: None,
            focus: cx.focus_handle(),
            reselect: None,
            open_after_load: None,
            reselect_renamed: false,
            list_reveal: None,
            menu_after_load: None,
            bg_menu_after_load: None,
            renamed: None,
            rename_after_load: false,
            reselect_many: None,
            pending_rename: false,
            picking: false,
            home_press: None,
            right_press: None,
            home_selected: None,
            home_groups: Vec::new(),
            home_at: None,
            home_tile: None,
            home_scroll: ScrollHandle::new(),
            home_reveal: None,
            home_tile_h: 0.,
            recent_when: RecentWhen::Any,
            recent_size: RecentSize::Any,
            recent_sort: RecentSort::Opened,
            recent_selected: HashSet::new(),
            recent_chk_at: None,
            zoom_acc: 0.0,
            pinch_acc: 0.0,
            name_hit: false,
            icon_hit: false,
            text_hit: false,
            slow_click: None,
            slow_click_serial: 0,
            hover_pick: None,
            hover_detail_target: None,
            hover_walk: None,
            hover_detail_serial: 0,
            grid_hover: None,
            col_pick: None,
            col_carry: None,
            place_back: None,
            col_no_autoselect: None,
            scroll_memory: Vec::new(),
            fold_memory: Default::default(),
            fold_back: None,
            row_memory: Vec::new(),
            place_row: None,
            back_row: None,
            center_reselect: false,
            first_click: None,
            load_serial: 0,
            soft_pending: None,
            space_hold: None,
            soft_started: Instant::now(),
            _watch: None,
            _watch_task: None,
            renaming: None,
            multi: None,
            net_place: Default::default(),
            _rename_sub: None,
            drag_origin: None,
            native_menu: false,
            prepared_menu: None,
            prefetch_serial: 0,
            pointer_away: false,
            marquee: None,
            name_targets: HashMap::new(),
            marquee_at: Point::default(),
            marquee_over: 0.,
            marquee_scrolling: false,
            typeahead: (String::new(), Instant::now()),
            recycle: None,
            _bin_sub: None,
            disk_usage: None,
            downloads: None,
            git: None,
            git_commits: None,
            column_cache: Default::default(),
            column_spec: None,
            column_reads: ColumnReads::default(),
            folder_sizes: Default::default(),
            adaptive_pending: false,
            pending_layout_properties: None,
            layout_seeded: false,
            layout_dir: None,
            size_queue: Default::default(),
            size_batches: Default::default(),
            size_polling: false,
            size_walk_only: Default::default(),
            col_scroll: ScrollHandle::new(),
            col_reveal: false,
            col_view_w: px(0.),
            col_key: None,
            col_root: None,
            col_scrolls: Default::default(),
            col_scrolled: HashSet::new(),
            _git_task: None,
            overlays: None,
            overlay_cancel: Arc::new(AtomicBool::new(false)),
            overlay_dir: None,
            overlay_asked: HashSet::new(),
            overlay_want: Vec::new(),
            _overlay_task: None,
            overlay_soon: None,
            git_last: None,
            git_path: prefs.git_path.clone(),
            git_soon: None,
            _slow_task: None,
            pending_nav_anim: Some(crate::nav_anim::NavTransition::BottomToTop),
            nav_anim: None,
            nav_anim_serial: 0,
        };
        this.load(cx);
        this
    }

    /// "Bağlantıdan indir…": asks for a link (one on the clipboard is filled in) and downloads it into this folder with HyperDownload.
    pub fn download_from_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Location::Path(dir) = self.location().clone() else { return };
        crate::hyperdownload::ask_link(dir, window, cx);
    }

    pub fn location(&self) -> &Location {
        self.history.current()
    }

    pub fn title(&self, cx: &App) -> String {
        if let Location::Tag(id) = self.location() {
            if let Some(d) = cx.global::<crate::tags::Tags>().0.def(*id) {
                return format!("{} {}", crate::t!("Etiket:"), crate::i18n::td(&d.name));
            }
        }
        if let Location::Shell { name, .. } = self.location() {
            if name.is_empty() {
                if let Some(t) = &self.shell_title {
                    return t.clone();
                }
            }
        }
        if let Location::Path(p) = self.location() {
            // a drive's root: its name as the sidebar has it, "Backup (D:)" or "Local Disk (C:)", not "D:\" (issue 1432; from the
            // drive list already read, nothing is asked of the drive here)
            if let Some(name) = self.places.read(cx).drives.iter().find(|d| same_root(&d.root, p)).map(crate::places::drive_name) {
                return name;
            }
            // (the cache only: reading the folder's attributes here would hold the window on a place that has to wake up first;
            // `warm_labels` fills the cache from a worker)
            if let Some(l) = rf_win::localized::label_if_known(p) {
                return l.to_string();
            }
        }
        if let Location::DiskUsage(p) = self.location() {
            return crate::disk_usage::title(p);
        }
        crate::i18n::td(&self.location().title())
    }

    pub fn tab_icon(&self) -> L {
        match self.location() {
            Location::Home => L::House,
            Location::Settings => L::Settings,
            Location::RecycleBin => L::Trash,
            Location::Search { .. } => L::Search,
            Location::Tag(_) => L::Tag,
            Location::Library { .. } => L::Library,
            Location::Shell { parsing, .. } if parsing.eq_ignore_ascii_case(rf_win::shellfolder::THIS_PC) => L::Monitor,
            Location::Shell { .. } => L::Usb,
            Location::DiskUsage(_) => L::ChartPie,
            Location::Downloads => L::ArrowDownToLine,
            Location::WhatsNew => L::Sparkles,
            Location::Path(p) if rf_win::network::server_root(p).is_some() => L::Server,
            // the archive itself or a folder inside it (name check only: no disk access here, not even for a `.001` name)
            Location::Path(p) if crate::archive_view::is_browsable_path_by_name(p) => L::FileArchive,
            Location::Path(p) => {
                if p.parent().is_none() {
                    L::HardDrive
                } else {
                    L::Folder
                }
            }
        }
    }

    // ---------- navigation ----------

    fn arm_nav_anim(&mut self, kind: Option<crate::nav_anim::NavTransition>) {
        if crate::settings::folder_animations().is_on() {
            self.pending_nav_anim = kind;
        } else {
            self.pending_nav_anim = None;
            self.nav_anim = None;
        }
    }

    fn commit_nav_anim(&mut self) {
        let Some(raw_kind) = self.pending_nav_anim.take() else { return };
        let Some(kind) = raw_kind.apply_pref(crate::settings::folder_animations()) else {
            self.nav_anim = None;
            return;
        };
        self.nav_anim_serial = self.nav_anim_serial.wrapping_add(1);
        self.nav_anim = Some((kind, self.nav_anim_serial, Instant::now()));
    }

    /// Plays a brief WinUI-style content transition when switching to an already-loaded tab.
    pub fn play_tab_entrance(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = crate::nav_anim::NavTransition::BottomToTop.apply_pref(crate::settings::folder_animations()) else {
            self.nav_anim = None;
            return;
        };
        self.pending_nav_anim = None;
        self.nav_anim_serial = self.nav_anim_serial.wrapping_add(1);
        self.nav_anim = Some((kind, self.nav_anim_serial, Instant::now()));
        cx.notify();
    }

    /// Wraps `el` in a clipped WinUI slide+fade layer while a transition is active; returns `el` untouched when idle or off.
    fn wrap_nav_anim(&mut self, el: AnyElement, allow_horizontal: bool) -> AnyElement {
        if !crate::settings::folder_animations().is_on() {
            self.nav_anim = None;
            return el;
        }
        let Some((kind, serial, started)) = self.nav_anim else {
            return el;
        };
        if !allow_horizontal && kind.is_horizontal() {
            self.nav_anim = None;
            return el;
        }
        let ms = kind.duration_ms();
        if started.elapsed() >= Duration::from_millis(ms + 120) {
            self.nav_anim = None;
            return el;
        }
        div()
            .flex_1()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .size_full()
                    .flex()
                    .flex_col()
                    .relative()
                    .child(el)
                    .with_animation(
                        ("folder-nav", serial),
                        Animation::new(Duration::from_millis(ms)).with_easing(|t| t),
                        move |el, t| {
                            let f = crate::nav_anim::frame(kind, t);
                            el.when(f.dx.abs() > 0.05, |d| d.left(px(f.dx)))
                                .when(f.dy.abs() > 0.05, |d| d.top(px(f.dy)))
                                .when(f.opacity < 0.999, |d| d.opacity(f.opacity))
                        },
                    ),
            )
            .into_any_element()
    }

    pub fn navigate(&mut self, to: Location, cx: &mut Context<Self>) {
        // Settings → "This PC opens Home": the drives are on Home too (and This PC is never put in the history)
        let to = if this_pc_to_home(cx.global::<crate::settings::Settings>().this_pc_opens_home, &to) { Location::Home } else { to };
        // the subfolders of a compared tab: the other pane opens the same folder (`compare::compare_follow`), once this one is done
        if let Some((other, there)) = self.compare_follow(&to, cx) {
            cx.defer(move |cx| {
                let _ = other.update(cx, |v, cx| v.navigate(there, cx));
            });
        }
        let anim_kind = crate::nav_anim::classify_navigation(self.location(), &to);
        self.remember_scroll();
        if to == Location::RecycleBin {
            self.recycle = None; // fresh listing each visit
            self._bin_sub = None;
        }
        // an archive browsed here: Windows' default app for archives can be rustyfiles too (a tip, once; suggest.rs)
        if let Location::Path(path) = &to {
            if crate::archive_view::may_be_archive_name(path) {
                crate::suggest::wanted(crate::suggest::Tip::Archives, cx);
            }
        }
        self.arm_nav_anim(anim_kind);
        self.history.navigate(to);
        self.filter.query.clear();
        self.load(cx);
    }

    pub fn back(&mut self, cx: &mut Context<Self>) {
        // in Settings a sub-page goes back to its category's cards first (the tab's history has one place for all of Settings)
        if *self.location() == Location::Settings && crate::settings_view::go_up(cx) {
            self.arm_nav_anim(Some(crate::nav_anim::NavTransition::LeftToRight));
            self.commit_nav_anim();
            cx.notify();
            return;
        }
        // in Disk usage Back goes up the folder the map shows first, as the mouse's Back button there does (issue 4227)
        if let (Location::DiskUsage(_), Some(dv)) = (self.location(), self.disk_usage.clone()) {
            if dv.read(cx).can_back() {
                dv.update(cx, |d, cx| d.back(cx));
                cx.notify();
                return;
            }
        }
        let from = self.location().clone();
        self.remember_scroll();
        if self.history.back().is_some() {
            self.arm_nav_anim(Some(crate::nav_anim::NavTransition::LeftToRight));
            self.select_where_i_came_from(&from, cx);
            let to = self.location().clone();
            self.return_to_place(&to);
            self.load(cx);
        }
    }

    /// Keeps where the list stands in the folder it shows now, for a Back or an Up that returns to it (`scroll_memory`).
    fn remember_scroll(&mut self) {
        const KEPT: usize = 64;
        let Some(path) = self.location().path().map(Path::to_path_buf) else { return };
        self.fold_memory.keep(&path, self.group, &self.collapsed);
        let y = self.scroll.0.borrow().base_handle.offset().y;
        self.scroll_memory.retain(|(p, _)| *p != path);
        self.scroll_memory.push((path.clone(), y));
        if self.scroll_memory.len() > KEPT {
            self.scroll_memory.remove(0);
        }
        self.row_memory.retain(|(p, ..)| *p != path);
        // the selected row, else the first row on the screen: with "Select the previous folder when going up" off nothing is selected
        // after Back, and the place has to be found by a row all the same (Discord: sorted by size, Back still landed elsewhere)
        let rh = self.row_h();
        let row = self
            .cursor
            .filter(|&vi| self.visible.get(vi).is_some_and(|ei| self.selected.contains(ei)))
            .or_else(|| (y < px(-0.5)).then(|| (-y / rh).ceil() as usize));
        if self.view_mode == ViewMode::Details
            && !self.grouped()
            && let Some(vi) = row
            && let Some(&ei) = self.visible.get(vi)
        {
            let from_top = rh * vi as f32 + y;
            self.row_memory.push((path, self.entries[ei as usize].name.to_string(), from_top));
            if self.row_memory.len() > KEPT {
                self.row_memory.remove(0);
            }
        }
    }

    /// The folder being returned to (Back, Up) gets its remembered place, and the folder one came out of (`reselect`) is brought to
    /// the middle when there is none. The place is kept also with "Select the previous folder when going up" off, when nothing is
    /// selected there (issue 668: back in a long folder, the list started at the top again).
    fn return_to_place(&mut self, to: &Location) {
        // (the columns layout keeps each column's own place: `col_scrolls`)
        if self.view_mode == ViewMode::Columns {
            return;
        }
        self.fold_back = to.path().and_then(|p| self.fold_memory.of(p).map(|(group, folded)| (p.to_path_buf(), group, folded)));
        let remembered = to.path().and_then(|p| self.scroll_memory.iter().rev().find(|(q, _)| q == p)).map(|(_, y)| *y);
        self.place_row = to.path().and_then(|p| self.row_memory.iter().rev().find(|(q, ..)| q == p)).map(|(_, name, at)| (name.clone(), *at));
        if self.reselect.is_some() {
            self.col_carry = remembered;
        } else {
            self.place_back = to.path().map(Path::to_path_buf).zip(remembered);
        }
        self.center_reselect = self.reselect.is_some() && remembered.is_none();
    }

    /// After going back: the folder one came out of is selected in the folder it is in and scrolled into view, as it is after
    /// going up, and under the same setting ("Select the previous folder when going up"). Issue 40: without it one's place in a
    /// long folder was lost at every Back.
    fn select_where_i_came_from(&mut self, from: &Location, cx: &mut Context<Self>) {
        if cx.global::<crate::settings::Settings>().select_previous_on_up
            && let Some(name) = rf_core::history::came_from(from, self.location())
        {
            self.reselect = Some(name);
        }
    }

    pub fn forward(&mut self, cx: &mut Context<Self>) {
        if let (Location::DiskUsage(_), Some(dv)) = (self.location(), self.disk_usage.clone()) {
            if dv.read(cx).can_forward() {
                dv.update(cx, |d, cx| d.forward(cx));
                cx.notify();
                return;
            }
        }
        self.remember_scroll();
        if self.history.forward().is_some() {
            self.arm_nav_anim(Some(crate::nav_anim::NavTransition::RightToLeft));
            self.load(cx);
        }
    }

    /// Jumps `n` steps through history (from the back/forward button menus).
    pub fn jump(&mut self, back: bool, n: usize, cx: &mut Context<Self>) {
        let from = self.location().clone();
        self.remember_scroll();
        let moved = if back { self.history.back_n(n) } else { self.history.forward_n(n) };
        if moved {
            self.arm_nav_anim(Some(if back { crate::nav_anim::NavTransition::LeftToRight } else { crate::nav_anim::NavTransition::RightToLeft }));
            if back {
                self.select_where_i_came_from(&from, cx);
                let to = self.location().clone();
                self.return_to_place(&to);
            }
            self.load(cx);
        }
    }

    pub fn up(&mut self, cx: &mut Context<Self>) {
        let cur = self.location().clone();
        if let Some(parent) = cur.parent() {
            // Settings → "Select the previous folder when going up"; in the columns layout always, as Left there walks back the way
            // one came (issue 73: "Back (left arrow) always takes you to top of parent folder")
            if self.view_mode == ViewMode::Columns || cx.global::<crate::settings::Settings>().select_previous_on_up {
                self.reselect = up_reselect_name(&cur, &parent, self.shell_title.as_deref());
            }
            self.return_to_place(&parent);
            self.navigate(parent, cx);
        }
    }

    /// Whether the list shows the ".." row now (Settings → `parent_row`; the Details and Grid layouts, Columns has its own parents).
    pub(crate) fn has_parent_row(&self, cx: &App) -> bool {
        self.view_mode != ViewMode::Columns && shows_parent_row(cx.global::<crate::settings::Settings>().parent_row, self.location())
    }

    /// The keyboard is on the ".." row: put there by Up or a click, and no item has been selected or given the cursor since.
    fn parent_row_focused(&self, cx: &App) -> bool {
        parent_row_holds_keyboard(self.parent_focus, self.cursor.is_none(), self.selected.is_empty(), self.tc_on, self.renaming.is_none())
            && self.has_parent_row(cx)
    }

    /// The keyboard goes onto the ".." row (Up from the first item, a click on the row). It is never selected: the items are let go,
    /// except the marks of Total Commander's keys (Settings → `tc_keys`), which the arrows take off only with `tc_arrows_unmark`.
    fn focus_parent_row(&mut self, cx: &mut Context<Self>) {
        if !self.tc_on || self.tc_unmark {
            self.selected.clear();
        }
        self.cursor = None;
        self.focus_walk = false;
        self.parent_focus = true;
        cx.notify();
    }

    /// Goes to `to`; when it is a folder above the one shown (a click on a folder of the address bar), as Up does it, any number of
    /// levels at once: the list comes back where it stood in that folder and the folder one came down through is selected, under the
    /// same setting (issue 1003: back to the top of the list instead). Anything else is an ordinary visit.
    pub fn go_up_to(&mut self, to: Location, cx: &mut Context<Self>) {
        let Some(name) = rf_core::history::child_toward(self.location(), &to) else {
            self.navigate(to, cx);
            return;
        };
        if self.view_mode == ViewMode::Columns || cx.global::<crate::settings::Settings>().select_previous_on_up {
            self.reselect = Some(name);
        }
        self.return_to_place(&to);
        self.navigate(to, cx);
    }

    fn invalidate_columns(&mut self) {
        self.column_cache.clear();
        self.column_reads.invalidate();
    }

    /// Drops a single folder's cached side-column listing and any pending read for it (issue 3818).
    fn forget_column(&mut self, dir: &Path) {
        self.column_cache.remove(dir);
        self.column_reads.forget(dir);
    }

    fn ensure_column(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        // (listed with other types or another order: everything is listed again)
        let now = (self.filter.patterns.clone(), self.filter.folders_only, self.sort);
        if self.column_spec.as_ref() != Some(&now) {
            self.invalidate_columns();
            self.column_spec = Some(now);
        }
        if self.column_cache.contains_key(&dir) {
            return;
        }
        let Some(generation) = self.column_reads.start(&dir) else { return };
        if self.column_cache.len() > 48 {
            self.column_cache.clear();
        }
        // the list's own visibility rules: hidden, system and dot files (issue 51: "Hidden files and dotfiles can't be hidden as
        // they can in other layouts"; the side columns only looked at the hidden attribute)
        // And, as the current column has them, the Open/Save window's file types and the list's sort. WHY (issue 1177, a video of an
        // app's Open window in Columns, "Programs" chosen as the type): a side column listed every file in the default order, and
        // the moment one of its files was clicked it became the current column, lost every file of another type and took the list's
        // order, so its content jumped under the pointer.
        let shown = Filter {
            show_hidden: self.filter.show_hidden,
            show_system: self.filter.show_system,
            dot_hidden: self.filter.dot_hidden,
            patterns: self.filter.patterns.clone(),
            folders_only: self.filter.folders_only,
            ..Default::default()
        };
        let spec = self.column_sort(&dir, cx);
        let d2 = dir.clone();
        let work = cx.background_spawn(async move {
            let mut v = Vec::new();
            // a folder inside an archive is not on disk: its column lists the archive entries as the main list does (issue 3006:
            // switching to the Columns layout inside an archive left the side columns empty and the files seemed to disappear)
            match crate::archive_view::split(&d2) {
                Some((archive, inner)) => {
                    if crate::archive_view::password_gate(&archive).is_none() {
                        v = crate::archive_view::list_inside(&archive, &inner).unwrap_or_default();
                    }
                }
                None => {
                    let _ = rf_win::list_dir(&d2, 4096, &|| false, &mut |b| v.extend(b));
                }
            }
            v.retain(|e| shown.accepts(e));
            v.sort_by(|a, b| spec.compare(a, b));
            v
        });
        cx.spawn(async move |this, cx| {
            let v = work.await;
            let _ = this.update(cx, |t, cx| {
                if t.column_reads.finish(&dir, generation) {
                    t.column_cache.insert(dir, Arc::new(v));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn render_col_rows(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let list_text = crate::settings::list_text_px(window);
        let hover_select = cx.global::<crate::settings::Settings>().select_on_hover;
        let ext = ExtDisplay::from_settings(cx.global::<crate::settings::Settings>());
        let alternating = cx.global::<crate::settings::Settings>().alternating_rows;
        let heat_now = cx.global::<crate::settings::Settings>().heatmap.then(now_ms);
        let p = Palette::for_window(window);
        let compare_marks = self.compare_marks(cx);
        // (what a screen reader says after a name is made only while one is connected: it is a clock read and four strings a row)
        let a11y = window.is_a11y_active();
        let mut out = Vec::with_capacity(range.len());
        for vi in range {
            let Some(&ei) = self.visible.get(vi) else { break };
            let e = &self.entries[ei as usize];
            let selected = self.selected.contains(&ei);
            let heat = heat_now.and_then(|now| entry_heat(e, now, p.dark));
            let parent = self.parent_of(ei).map(|d| d.to_path_buf());
            let cat = parent.as_deref().map_or_else(|| icons::category(e), |d| self.images.update(cx, |c, cx| c.entry_category(d, e, cx)));
            // (a folder shows what is in it, as in Details)
            let previews = cx.global::<crate::settings::Settings>().show_thumbnails;
            let shell_icon = parent.and_then(|d| self.images.update(cx, |c, cx| c.row_picture(&d, e, previews, cx)));
            let overlay = self.overlay_of(ei, px(16.), cx);
            let e = &self.entries[ei as usize];
            let is_dir = e.is_dir();
            let dim = e.is_hidden() || e.is_cloud_placeholder() || (crate::cut_marks::any() && self.path_of(ei).is_some_and(|p| crate::cut_marks::is_cut(&p)));
            // the rename box, as in the Details rows (issue 319: the columns drew none, so F2 seemed to do nothing while the keys
            // went to a box that was not on the screen)
            let rename_input = self.renaming.as_ref().filter(|(i, _)| *i == ei).map(|(_, inp)| inp.clone());
            let name_el: AnyElement = match rename_input {
                Some(inp) => inp.capture_rtl_actions(div())
                    .capture_key_down({
                        let input = inp.clone();
                        cx.listener(move |_, ev: &KeyDownEvent, _, cx| input.handle_rtl_key_down(ev, cx))
                    })
                    .flex_1()
                    .min_w_0()
                    .h(px(24.))
                    .ml(px(-RENAME_INSET))
                    .mr(px(-(RENAME_INSET + 2.)))
                    .px(px(RENAME_INSET - 1.))
                    .rounded(px(4.))
                    .bg(p.card_bg)
                    .border_1()
                    .border_color(p.accent)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // several items renamed at once: the right button inserts a number or a date (issue 435)
                    // (in the capture phase: the text box takes the right button itself; opened on the release, as the list's own menu is)
                    .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                            this.multi_rename_menu(window, cx);
                        }
                    }))
                    // a press anywhere else applies the new name, as in Explorer (issue 180)
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                    // (the label's size: the kit's small box writes 14 px, and with File Explorer's measures the name is 12, so it
                    // grew while it was being renamed)
                    .child(inp.render_single(Some(list_text), px(RENAME_TEXT_LIFT), false, false))
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .when(dim, |d| d.opacity(0.6))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true))
                    .child(crate::rtl::display_text(&self.row_label(e, ext, self.renamed.as_ref())))
                    .into_any_element(),
            };
            out.push(
                h_flex()
                    .id(("crow", vi))
                    // as a Details row (see `render_rows`)
                    .role(Role::ListBoxOption)
                    .aria_label(crate::rtl::display_text(&self.row_label(e, ext, self.renamed.as_ref())))
                    .when(a11y, |d| d.aria_description(a11y_item_description(e, None)))
                    .aria_selected(selected)
                    .when(self.cursor == Some(vi), |d| d.aria_active_descendant())
                    .w_full()
                    .h(px(28.))
                    .px_2()
                    .gap_2()
                    .items_center()
                    .rounded(theme::RADIUS_SM)
                    .text_size(list_text)
                    .relative()
                    .when(hand_cursor(cx.global::<crate::settings::Settings>().single_click, is_dir), |d| d.cursor_pointer())
                    .when(selected, |d| d.bg(p.selection).child(theme::selection_pill(&p)))
                    // Settings → "Alternating row colors", as in Details
                    .when(!selected && alternating && vi % 2 == 1, |d| d.bg(p.stripe()))
                    // the "Recent changes heatmap" (Sort and group menu), as in Details
                    .when_some(heat.filter(|_| !selected), |d, h| d.bg(h))
                    .when(!selected, |d| d.hover(|s| s.bg(if alternating { p.stripe_hover() } else { p.hover })))
                    .child(div().flex_shrink_0().relative().on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.icon_hit = true)).child(download_marked(link_marked(
                        faded(match &shell_icon {
                            Some(im) => img(im.clone()).size(px(16.)).flex_shrink_0().into_any_element(),
                            None => crate::settings::loading_icon(icons::icon_for(cat), px(16.), theme::kind_color(cat, p.dark), is_dir),
                        }, dim, px(16.)),
                        px(16.),
                        e.link,
                        overlay,
                    ), self.part_frac(ei))).when_some(self.path_of(ei).and_then(|p| crate::tags::first_color(&p, cx)), |d, c| d.child(crate::tags::corner_dot(c, p.card_bg))))
                    .child(name_el)
                    .children(compare_marks.as_ref().and_then(|m| self.compare_mark_of(m, ei)).map(|m| compare::badge(m, vi)))
                    .when(is_dir, |d| d.child(Icon::new(L::ChevronRight).size(px(12.)).text_color(p.text_tertiary)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_row_mouse_down(vi, ev, window, cx)),
                    )
                    .on_mouse_up(MouseButton::Left, cx.listener(move |this, ev: &MouseUpEvent, _, cx| this.on_row_mouse_up(vi, ev, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| this.on_row_right_down(vi, None, window, cx)),
                    )
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.middle_open(vi, ev.modifiers.shift, ev.position, cx)))
                    .when_some(self.path_of(ei), |d, path| file_drop_target(d, path, is_dir, &p, Some(cx.entity().downgrade())))
                    .on_hover(cx.listener(move |this, on: &bool, window, cx| {
                        this.item_hover(vi, *on, window, cx);
                        if hover_select {
                            this.hover_row(vi, *on, cx);
                        }
                    }))
                    .into_any_element(),
            );
        }
        out
    }

    fn render_columns(&mut self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        // (a place that is no folder, a tag or search results, is the current column alone: it was an empty view, issue 255)
        let cur = self.current_dir();
        // The ancestor columns, each highlighting the child on the current path.
        let dirs = cur.as_deref().map(|c| column_ancestors(c, self.col_root.as_deref())).unwrap_or_default();
        let ancestors: Vec<(PathBuf, String)> = dirs
            .iter()
            .enumerate()
            .filter_map(|(i, d)| {
                let child = dirs.get(i + 1).map(PathBuf::as_path).or(cur.as_deref())?;
                Some((d.clone(), rf_core::history::display_name(child)))
            })
            .collect();
        if let Some(c) = &cur {
            self.col_root = Some(dirs.first().unwrap_or(c).clone());
        }
        let next_dir = self.cursor_entry().filter(|&ei| self.entries[ei as usize].is_dir()).and_then(|ei| self.path_of(ei));
        for (d, _) in &ancestors {
            self.ensure_column(d.clone(), cx);
        }
        if let Some(n) = &next_dir {
            self.ensure_column(n.clone(), cx);
        }
        let key = (cur.clone().unwrap_or_default(), next_dir.clone());
        if self.col_key.as_ref() != Some(&key) {
            self.col_key = Some(key);
            self.col_reveal = true;
        }
        // Show the last column: the strip scrolled as far right as its columns reach (each COL_W wide), after a move to another folder
        // and whenever the list's width changes (`content_width`, measured every frame; a change draws again). `scroll_to_item` was
        // used: it waited for a frame an idle window never drew, and nothing followed a resize, so a narrow window showed the current
        // column off to the right; the wheel hid that by scrolling the strip sideways until issue 560 stopped it.
        if self.col_view_w != self.content_width {
            self.col_view_w = self.content_width;
            self.col_reveal = true;
        }
        if std::mem::take(&mut self.col_reveal) {
            let n_cols = ancestors.len() + 1 + usize::from(next_dir.is_some());
            let over = (COL_W * n_cols as f32 - self.content_width).max(px(0.));
            self.col_scroll.set_offset(point(-over, px(0.)));
        }

        let entity = cx.entity();
        let mut strip = h_flex().id("columns").size_full().overflow_x_scroll().track_scroll(&self.col_scroll);
        // The wheel scrolls the column under the pointer, not the strip sideways (issue 560: GPUI turns a vertical wheel into a sideways
        // scroll of a box that scrolls only sideways, and the column and the strip both moved). Sideways: Shift+wheel, a tilt wheel, a
        // touchpad, or clicking into a column.
        strip.style().restrict_scroll_to_axis = Some(true);
        for (k, (dir, on_path)) in ancestors.into_iter().enumerate() {
            let list = self.column_cache.get(&dir).cloned();
            let handle = self.col_scrolls.entry(dir.clone()).or_insert_with(UniformListScrollHandle::new).clone();
            // Bring the highlighted child into view once its listing is loaded.
            if let Some(l) = &list {
                if self.col_scrolled.insert((dir.clone(), on_path.clone())) {
                    if let Some(i) = l.iter().position(|e| *e.name == *on_path) {
                        handle.scroll_to_item(i, ScrollStrategy::Center);
                    }
                }
            }
            strip = strip.child(static_column(("col-anc", k).into(), dir, list, Some(on_path), Some(handle), p, entity.clone()));
        }
        let count = self.visible.len();
        strip = strip.child(
            div()
                .w(COL_W)
                .flex_shrink_0()
                .h_full()
                .border_r_1()
                .border_color(p.divider)
                .relative()
                .child(
                    restrict_column_scroll(uniform_list("col-cur", count, cx.processor(|this, range, window, cx| this.render_col_rows(range, window, cx))))
                        .track_scroll(&self.scroll)
                        .size_full()
                        .p_1(),
                )
                // the thin scrollbar of the other layouts (issue 560)
                .when(count > 0, |d| d.child(Scrollbar::vertical(&self.scroll).id("col-cur-scrollbar").mode(scrollbar_mode()))),
        );
        if let Some(nd) = next_dir {
            let list = self.column_cache.get(&nd).cloned();
            // (its scroll position is kept too: a click in it makes it the list's column, which starts where it stood)
            let handle = self.col_scrolls.entry(nd.clone()).or_insert_with(UniformListScrollHandle::new).clone();
            strip = strip.child(static_column("col-next".into(), nd, list, None, Some(handle), p, entity));
        }
        // the columns pass the window's width with no bar to scroll through them (issue 3572). Hover reveals it as well as scrolling:
        // clicking a file in the last column keeps the same columns and offset, so no scroll shows the bar again, and after it faded
        // there was nothing to drag back to the parent columns (reported on 1.3.1-beta.1).
        div()
            .relative()
            .size_full()
            .child(strip)
            .child(
                Scrollbar::horizontal(&self.col_scroll).id("columns-hscrollbar").mode(match scrollbar_mode() {
                    ScrollbarMode::Always => ScrollbarMode::Always,
                    _ => ScrollbarMode::Hover,
                }),
            )
            .into_any_element()
    }

    /// The bin page of this tab, made now if this tab has not shown it yet: the page draws through it, and the command bar over the page
    /// reads it (a bar can be asked for before this tab has ever drawn the page). The tab draws again whenever the bin changes, so the
    /// bar's buttons and its count stay true.
    pub(crate) fn bin_view(&mut self, cx: &mut Context<Self>) -> Entity<crate::recycle_view::RecycleView> {
        if let Some(rv) = &self.recycle {
            return rv.clone();
        }
        let images = self.images.clone();
        let rv = cx.new(|cx| crate::recycle_view::RecycleView::new(images, cx));
        self._bin_sub = Some(cx.observe(&rv, |_, _, cx| cx.notify()));
        self.recycle = Some(rv.clone());
        rv
    }

    /// An arrow key while the Recycle Bin page is shown (issue 4440): the bin page moves its own selection. The page
    /// has handlers of its own for when it has the keyboard; this is for when this list has it (after Tab or the
    /// address bar). `false` anywhere else.
    fn bin_key_move(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) -> bool {
        match (self.location(), self.recycle.clone()) {
            (Location::RecycleBin, Some(rv)) => {
                rv.update(cx, |r, cx| r.key_move(delta, extend, cx));
                true
            }
            _ => false,
        }
    }

    /// Delete / Shift+Delete while the Recycle Bin page is shown (the folder list has the keyboard, e.g. after the address bar):
    /// the bin page deletes its own selection for good, after its own confirmation. `false` anywhere else.
    fn bin_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match (self.location(), self.recycle.clone()) {
            (Location::RecycleBin, Some(rv)) => {
                rv.update(cx, |r, cx| r.delete_selected(window, cx));
                true
            }
            _ => false,
        }
    }

    /// The disk analysis made in this pane, if there is one.
    /// Whether Back / Forward have somewhere to go: the tab's history, or in Disk usage the folders of its map (issue 4227).
    pub(crate) fn can_back(&self, cx: &App) -> bool {
        self.history.can_back() || self.disk_usage_shown(cx).is_some_and(|d| d.can_back())
    }

    pub(crate) fn can_forward(&self, cx: &App) -> bool {
        self.history.can_forward() || self.disk_usage_shown(cx).is_some_and(|d| d.can_forward())
    }

    fn disk_usage_shown<'a>(&'a self, cx: &'a App) -> Option<&'a crate::disk_usage::DiskUsageView> {
        match (self.location(), &self.disk_usage) {
            (Location::DiskUsage(_), Some(dv)) => Some(dv.read(cx)),
            _ => None,
        }
    }

    pub(crate) fn analysis(&self) -> Option<Entity<crate::disk_usage::DiskUsageView>> {
        self.disk_usage.clone()
    }

    /// The Recycle Bin page reads the bin again; nothing anywhere else (issue 609: a tab showing the bin did not see what another
    /// tab had just recycled; the bin sends no change notice we watch).
    pub(crate) fn reload_bin(&mut self, cx: &mut Context<Self>) {
        if let (Location::RecycleBin, Some(rv)) = (self.location(), self.recycle.clone()) {
            rv.update(cx, |r, cx| r.reload(cx));
        }
    }

    /// A drive that could not be read because BitLocker keeps it locked: Windows' own unlock window opens, as from Explorer, and
    /// the folder is read again once the drive is open (Discussion 711).
    fn offer_bitlocker_unlock(&mut self, cx: &mut Context<Self>) {
        let Some(letter) = self.location().path().and_then(|p| p.to_str()).and_then(|p| p.chars().next()).filter(|c| c.is_ascii_alphabetic())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let locked = cx.background_spawn(async move { rf_win::volume::bitlocker_locked(letter) }).await;
            if !locked {
                return;
            }
            let _ = this.update(cx, |v, cx| {
                v.error = Some(t!("Bu sürücü BitLocker ile kilitli. Kilidini açmak için Windows'un parola penceresi açıldı.").to_string());
                cx.notify();
            });
            let open = cx
                .background_spawn(async move {
                    let _ = rf_win::volume::bitlocker_unlock_prompt(letter);
                    !rf_win::volume::bitlocker_locked(letter)
                })
                .await;
            if open {
                let _ = this.update(cx, |v, cx| v.refresh(cx));
            }
        })
        .detach();
    }

    /// Shows `text` where the folder's items would be, as a listing that failed shows its error.
    pub(crate) fn show_error(&mut self, text: String, cx: &mut Context<Self>) {
        self.error = Some(text);
        cx.notify();
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // (a customised folder's icon may have changed without its time or attributes: ask for those again)
        crate::image_cache::refresh_folder_icons();
        if let Some(p) = self.location().path() {
            rf_win::thumbs::refresh_pictures_of(p);
        }
        self.invalidate_columns();
        // F5 measures folder sizes afresh (deep changes don't move a folder's own date)
        if let Some(p) = self.location().path() {
            rf_win::foldersize::shared_cache().invalidate(p);
            rf_win::everything::forget(p);
        }
        if matches!(self.location(), Location::Home) {
            self.places.update(cx, |p, cx| p.refresh(cx));
        }
        if let (Location::RecycleBin, Some(rv)) = (self.location(), self.recycle.clone()) {
            rv.update(cx, |r, cx| r.reload(cx));
        }
        // (the disk analysis measures again on F5: issue 2172. The call sat in reload_bin, which also runs when a tab comes
        // to the front, so switching tabs threw away a finished analysis and walked the whole drive again)
        if let (Location::DiskUsage(_), Some(dv)) = (self.location(), self.disk_usage.clone()) {
            dv.update(cx, |d, cx| d.rescan(cx));
        }
        // folders whose size was asked for are measured again, not forgotten
        let measured: Vec<PathBuf> = self.folder_sizes.keys().cloned().collect();
        // (issue 3908: F5 in a plain folder lists it again through the soft swap the watcher uses, so the
        // selection, the cursor and the scroll place stay where they were. The hard load clears all three
        // and sends the list back to the top, and the keyboard focus went with them)
        if refresh_keeps_place(self.location(), self.loading, self.error.is_some()) {
            // sizes are measured afresh, as the hard load does: the remembered ones go and the folders
            // whose size was asked for are asked again below
            self.folder_sizes.clear();
            self.size_queue.clear();
            for (b, _) in self.size_batches.drain(..) {
                b.cancel();
            }
            self.refresh_git(cx);
            self.refresh_overlays(cx);
            self.load_inner(true, cx);
        } else {
            self.load(cx);
        }
        for p in measured {
            self.folder_size(p, cx);
        }
    }

    /// Re-reads git status for the current folder in the background (no-op outside a repo).
    /// [`Self::refresh_git`] for changes on the disk: at most every 2 s (each one runs `git
    /// status`, a process; a folder being written to would start one per change), the last
    /// change always followed by one.
    fn refresh_git_soon(&mut self, cx: &mut Context<Self>) {
        const GAP: std::time::Duration = std::time::Duration::from_secs(2);
        if self.git_soon.is_some() {
            return; // one is already waiting
        }
        let wait = self.git_last.map_or(std::time::Duration::ZERO, |t| GAP.saturating_sub(t.elapsed()));
        if wait.is_zero() {
            self.refresh_git(cx);
            return;
        }
        self.git_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                v.git_soon = None;
                if v.git.is_some() {
                    v.refresh_git(cx);
                }
            });
        }));
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        self.git_last = Some(Instant::now());
        let Some(dir) = self.location().path().map(|p| p.to_path_buf()).filter(|_| !self.is_search() && cx.global::<crate::settings::Settings>().git_integration) else {
            self.git = None;
            return;
        };
        let commits = self.commit_cols_on(cx);
        let d = dir.clone();
        let work = cx.background_spawn(async move {
            let root = rf_win::git::repo_root(&d)?;
            let status = match RunningScan::join(&root) {
                Ok(scan) => scan.finish(rf_win::git::status(&root).ok().map(Arc::new)),
                Err(wait) => wait.await.ok().flatten(),
            };
            Some((status?, root))
        });
        self._git_task = Some(cx.spawn(async move |this, cx| {
            let got = work.await;
            let Ok(Some(log)) = this.update(cx, |v, cx| {
                let (st, root) = got.map_or((None, None), |(s, r)| (Some(s), Some(r)));
                v.git = st.clone();
                cx.notify();
                // the status shows first; the commit columns follow from a slower `git log`
                let (st, root) = (st?, root?);
                commits.then(|| {
                    cx.background_spawn(async move {
                        // untracked / ignored children have no commit: don't scan history for them
                        let names: Vec<String> = std::fs::read_dir(&dir)
                            .map(|rd| {
                                rd.flatten()
                                    .map(|e| e.file_name().to_string_lossy().into_owned())
                                    .filter(|n| n != ".git")
                                    .filter(|n| {
                                        !matches!(
                                            rf_win::git::state_for_child(&st, &dir, n),
                                            Some(rf_win::git::FileState::Untracked | rf_win::git::FileState::Ignored)
                                        )
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        Arc::new(rf_win::git::last_commits_of_children(&root, &dir, &names, 5_000))
                    })
                })
            }) else {
                return;
            };
            let log = log.await;
            let _ = this.update(cx, |v, cx| {
                v.git_commits = Some(log);
                cx.notify();
            });
        }));
    }

    /// Starts asking for the overlays of the current folder's items (`rf_win::overlays`), after a listing or a change on the disk.
    /// Only plain folders on a disk or a share. Only the items drawn are asked, as Explorer does ([`Self::overlay_of`]): every
    /// handler is asked about every item on one thread, about 0.6 ms an item here, so asking a whole folder up front kept one core
    /// busy for 3 seconds in a folder of 5 000 files or more (a Discord report of the speed test using one core, 2026-12-13).
    fn refresh_overlays(&mut self, cx: &mut Context<Self>) {
        self.overlay_cancel.store(true, Ordering::Relaxed);
        self.overlay_cancel = Arc::new(AtomicBool::new(false));
        self._overlay_task = None;
        self.overlay_asked.clear();
        self.overlay_want.clear();
        self.overlay_dir = self.location().path().map(|p| p.to_path_buf()).filter(|d| {
            let s = d.to_string_lossy();
            let plain = (s.len() >= 2 && s.as_bytes()[1] == b':') || (s.starts_with(r"\\") && !s.starts_with(r"\\?\"));
            plain && !self.is_search() && !crate::nav_touch::may_hold_archive(d)
        }).filter(|_| cx.global::<crate::settings::Settings>().show_overlays);
        if self.overlay_dir.is_none() {
            self.overlays = None;
        }
        // the items on screen are drawn again and ask (a change on the disk keeps the marks shown until their new answer)
        cx.notify();
    }

    /// Asks for the overlays of the names drawn and not asked yet, a batch at a time, until none are left.
    fn ask_overlays(&mut self, cx: &mut Context<Self>) {
        if self._overlay_task.is_some() {
            return;
        }
        self._overlay_task = Some(cx.spawn(async move |this, cx| {
            loop {
                let Ok(Some((dir, names, cancel))) = this.update(cx, |v, _| {
                    let names = std::mem::take(&mut v.overlay_want);
                    if names.is_empty() {
                        return None;
                    }
                    Some((v.overlay_dir.clone()?, names, v.overlay_cancel.clone()))
                }) else {
                    break;
                };
                let asked = names.clone();
                let strings: Vec<String> = names.iter().map(|n| n.to_string()).collect();
                let stop = cancel.clone();
                let got = cx.background_spawn(async move { rf_win::overlays::indexes(&dir, strings, stop) }).await;
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let _ = this.update(cx, |v, cx| {
                    let mut map: std::collections::HashMap<Arc<str>, i32> = v.overlays.as_deref().cloned().unwrap_or_default();
                    for n in &asked {
                        map.remove(n);
                    }
                    let found: std::collections::HashMap<&str, i32> = got.iter().map(|(n, i)| (n.as_str(), *i)).collect();
                    for n in &asked {
                        if let Some(i) = found.get(&**n) {
                            map.insert(n.clone(), *i);
                        }
                    }
                    if v.overlays.as_ref().is_none_or(|o| **o != map) {
                        v.overlays = Some(Arc::new(map));
                        cx.notify();
                    }
                });
            }
            let _ = this.update(cx, |v, _| v._overlay_task = None);
        }));
    }

    /// [`Self::refresh_overlays`] for changes on the disk: once things calm down for a moment (a sync program changes a file's mark
    /// after writing it).
    fn refresh_overlays_soon(&mut self, cx: &mut Context<Self>) {
        if self.overlay_soon.is_some() {
            return;
        }
        self.overlay_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = this.update(cx, |v, cx| {
                v.overlay_soon = None;
                v.refresh_overlays(cx);
            });
        }));
    }

    /// The overlay picture over item `ei`'s icon drawn `size` wide, when another program marks it.
    fn overlay_of(&mut self, ei: u32, size: Pixels, cx: &mut Context<Self>) -> Option<Arc<gpui::RenderImage>> {
        if !cx.global::<crate::settings::Settings>().show_overlays {
            return None;
        }
        self.overlay_dir.as_ref()?;
        // (the columns view also shows other folders' items)
        if self.parent_of(ei)? != self.location().path()? {
            return None;
        }
        let e = self.entries.get(ei as usize)?;
        // links are left out: rustyfiles draws their arrow itself
        if !e.link && !self.overlay_asked.contains(&e.name) {
            let name = e.name.clone();
            self.overlay_asked.insert(name.clone());
            self.overlay_want.push(name);
            self.ask_overlays(cx);
        }
        let index = *self.overlays.as_ref()?.get(&*self.entries.get(ei as usize)?.name)?;
        let device = ((f32::from(overlay_box(size)) * 2.0) as u32).max(32);
        self.images.update(cx, |c, cx| c.overlay(index, device, cx))
    }

    fn commit_cols_on(&self, cx: &App) -> bool {
        let c = self.col_prefs(cx);
        c.git_message || c.git_author || c.git_date || c.git_hash
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        // This PC reached by Back, Forward, a saved session or a pane made on it (not by `navigate`): Home takes its place in the
        // history, so Back does not land on it again and again
        if this_pc_to_home(cx.global::<crate::settings::Settings>().this_pc_opens_home, self.location()) {
            self.history.replace_current(Location::Home);
        }
        // The Downloads page is let go when the tab leaves it: it asks the add-on every 600 ms for
        // as long as it exists. Coming back makes it again and asks at once, as the Recycle Bin
        // page already does. The disk usage page stays: going from the analysis into a folder and
        // back must not scan the drive again.
        if !downloads_kept(self.location()) {
            self.downloads = None;
        }
        // (another listing: a click made before it is not the first click of a double click in it)
        self.load_serial += 1;
        // (the ".." row of the folder that goes does not keep the keyboard in the next one)
        self.parent_focus = false;
        // the letters typed to select an item belong to the folder that goes: kept for their 900 ms, "s" (Enter) "d" looked for "sd" in
        // the new folder and found nothing, so keyboard users going down three folders by first letters lost a key at each step
        // (issue 1753)
        self.typeahead.0.clear();
        // an item's tip is about an item of the folder that goes: it went only when the pointer moved, so after the mouse's Back
        // button it stayed on the screen over the other folder (Discord, 2026-12-10)
        crate::hover_tip::dismiss(cx);
        // every folder landed on (navigating, Back/Forward, a refresh) is remembered for the palette's folder search
        crate::folder_history::record(self.location());
        // (Home lists the recent items, which the places read later in a start that opens a folder: see `Places::first_recent`)
        if matches!(self.location(), Location::Home) {
            self.places.update(cx, |p, cx| p.ensure_recent(cx));
        }
        self.apply_folder_layout(cx);
        // Back or Up: the groups that were folded there are folded again, under the same grouping only (issue 4828); the rows
        // take them as they are built
        if let Some((path, group, folded)) = self.fold_back.take()
            && self.location().path() == Some(path.as_path())
            && self.group == group
        {
            self.collapsed = folded;
        }
        self.images.update(cx, |c, _| c.cancel_pending());
        self.git = None;
        self.git_commits = None;
        self.refresh_git(cx);
        self.overlay_cancel.store(true, Ordering::Relaxed);
        self.overlays = None;
        self._overlay_task = None;
        self.overlay_dir = None;
        self.overlay_asked.clear();
        self.overlay_want.clear();
        self.overlay_soon = None;
        self.renaming = None;
        self.tag_paths.clear();
        self._rename_sub = None;
        self.multi = None;
        self.renamed = None;
        self.load_inner(false, cx);
        self.start_watch(cx);
        self.warm_labels(cx);
    }

    /// The localized names of the folders in the path (the breadcrumb and the tab title show them) are read from the disk on a
    /// worker, and the view is drawn again when one of them is found. The drawing itself only looks in the cache, so a place that is
    /// slow to answer cannot hold the window: until the answer comes the folders show under their real names.
    fn warm_labels(&self, cx: &mut Context<Self>) {
        let (Location::Path(path) | Location::Search { root: path, .. }) = self.location() else { return };
        let paths = crate::nav_touch::label_paths(path);
        if paths.iter().all(|p| rf_win::localized::is_known(p)) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { rf_win::localized::warm(paths) }).await;
            if found > 0 {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    /// Re-lists the current folder in the background and swaps the result in, keeping
    /// selection and scroll position (used by the folder watcher and after file operations).
    pub fn soft_reload(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.location().path().is_none() || self.is_search() {
            return;
        }
        // Dropping the current folder from the side-column cache keeps a parent click from showing the old listing (issue 3818).
        if let Some(dir) = self.location().path().map(Path::to_path_buf) {
            self.forget_column(&dir);
        }
        if self.git.is_some() {
            self.refresh_git_soon(cx);
        }
        self.load_inner(true, cx);
    }

    /// A transfer or a deletion is over. Read again when it changed what is shown here and no notice of that can be relied on: the folder is on a
    /// network drive or in a WSL distribution, or its watcher could not be started. A server's folder (FTP, SFTP) never has a watcher:
    /// it was left out here, as a paste read it again itself, but a drop did not, and what it brought stayed unlisted until F5
    /// (issue 3412). The side columns of the columns layout have no watcher at all.
    pub(crate) fn reread_touched(&mut self, touched: &rf_core::touched::Touched, cx: &mut Context<Self>) {
        // Results from many folders (search, a tag, a library) have no watcher and are never read again: a file deleted or moved away
        // from them stayed listed until F5, and a second delete said "The system cannot find the file" (issues 1756, 1722). The items
        // in the folders this operation changed are looked at on the disk, off this thread, and the ones that are gone leave the list.
        if self.is_search() {
            self.drop_gone_results(touched, cx);
            return;
        }
        // A folder's size covers everything under it, and its parent's change notices say nothing of what happens inside it: after a
        // deletion or a paste inside a folder of this list, its size stayed as it was until F5 (issue 965). Those folders are
        // measured again, as F5 does, not forgotten.
        let stale: Vec<PathBuf> = self.folder_sizes.keys().filter(|d| touched.inside(d)).cloned().collect();
        if !stale.is_empty() {
            for d in stale {
                self.folder_sizes.remove(&d);
                rf_win::foldersize::shared_cache().invalidate(&d);
                self.folder_size(d, cx);
            }
            cx.notify();
        }
        let columns = self.column_cache.len();
        self.column_cache.retain(|dir, _| touched.changed(dir).is_none());
        if self.column_cache.len() != columns {
            cx.notify();
        }
        let Some(path) = self.location().path() else { return };
        let Some(remote) = touched.changed(path) else { return };
        if !remote && self._watch.is_some() {
            return;
        }
        if !self.loading {
            self.reread(cx);
            return;
        }
        // It is being listed right now (a slow share, F5 during the move): that listing may have read the folder before the last item
        // left it, so it is read once more afterwards. Another listing begun meanwhile began after the operation and needs nothing.
        let serial = self.load_serial;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                let over = this.update(cx, |v, cx| {
                    let over = v.load_serial != serial || !v.loading;
                    if v.load_serial == serial && !v.loading {
                        v.reread(cx);
                    }
                    over
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }

    fn reread(&mut self, cx: &mut Context<Self>) {
        if reread_is_hard(self.location(), self.error.is_some()) { self.load(cx) } else { self.soft_reload(cx) }
    }

    /// The results (search, tag, library) in folders `touched` changed that no longer exist on the disk leave the list (see
    /// [`Self::reread_touched`]). Asked off this thread; a new search begun meanwhile is left alone.
    fn drop_gone_results(&mut self, touched: &rf_core::touched::Touched, cx: &mut Context<Self>) {
        let maybe: Vec<(Arc<std::path::Path>, Arc<str>)> = self
            .entries
            .iter()
            .zip(&self.parents)
            .filter(|(_, dir)| touched.changed(dir).is_some())
            .map(|(e, dir)| (dir.clone(), e.name.clone()))
            .collect();
        if maybe.is_empty() {
            return;
        }
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let gone: HashSet<(Arc<std::path::Path>, Arc<str>)> = cx
                .background_executor()
                .spawn(async move { maybe.into_iter().filter(|(dir, name)| std::fs::symlink_metadata(dir.join(&**name)).is_err()).collect() })
                .await;
            if gone.is_empty() {
                return;
            }
            let _ = this.update(cx, |v, cx| {
                if v.generation != generation || v.parents.len() != v.entries.len() {
                    return;
                }
                let mut entries = Vec::with_capacity(v.entries.len());
                let mut parents = Vec::with_capacity(v.parents.len());
                for (e, dir) in v.entries.iter().zip(&v.parents) {
                    if !gone.contains(&(dir.clone(), e.name.clone())) {
                        entries.push(e.clone());
                        parents.push(dir.clone());
                    }
                }
                if entries.len() == v.entries.len() {
                    return;
                }
                v.parents = parents;
                v.swap_in(entries, None, None, None, cx);
            });
        })
        .detach();
    }

    /// An archive's contents changed: an operation of ours rewrote it (`workspace::reread_archive`), or its own file changed on the
    /// disk (see [`Self::start_watch`]). A pane on the archive or on a folder in it reads the listing again; nothing can be patched by
    /// name, and the change notice cannot come for the pane's own path (it is not a folder on the disk).
    pub(crate) fn reread_archive(&mut self, archive: &Path, cx: &mut Context<Self>) {
        let Some(dir) = self.location().path().map(Path::to_path_buf) else { return };
        if !crate::archive_view::holds(archive, &dir) {
            return;
        }
        let columns = self.column_cache.len();
        self.column_cache.retain(|d, _| !crate::archive_view::holds(archive, d));
        if self.column_cache.len() != columns {
            cx.notify();
        }
        if !self.loading {
            self.soft_reload(cx);
            return;
        }
        // It is being listed right now: that listing may have read the archive before it was written, so it is read once more
        // afterwards (as `reread_touched` does for a folder)
        let serial = self.load_serial;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let over = this.update(cx, |v, cx| {
                    let over = v.load_serial != serial || !v.loading;
                    if v.load_serial == serial && !v.loading {
                        v.soft_reload(cx);
                    }
                    over
                });
                if over.unwrap_or(true) {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_watch(&mut self, cx: &mut Context<Self>) {
        self._watch = None;
        self._watch_task = None;
        if self.is_search() {
            return;
        }
        let Some(path) = self.location().path().map(|p| p.to_path_buf()) else { return };
        if rf_win::ftp::is_remote(&path) {
            return; // no change notifications over FTP; F5 refreshes
        }
        let (tx, mut rx) = mpsc::unbounded::<Option<Vec<(String, Option<Entry>)>>>();
        // a plain folder is patched with what changed; inside an archive it is listed again
        // (read from the names alone: asking the disk here, on the UI thread, held the window for the seconds a WSL distribution
        // needs to start; a folder that is merely named like an archive is just listed again on a change)
        let patchable = !crate::nav_touch::may_hold_archive(&path);
        // Opening the directory handle can block (offline network share): do it off the UI thread.
        let setup = cx.background_spawn(async move {
            // A folder inside an archive has no directory handle to watch: its own folder watches the archive file instead, and a
            // change to that file is a change of this listing (nothing can be patched by name there).
            if let Some((dir, archive)) = crate::archive_view::watch_plan(&path) {
                let watched = rf_win::watch::watch_dir_changes(&dir, std::time::Duration::from_millis(150), move |ch| {
                    let changed = ch.rescan || ch.names.iter().any(|n| crate::archive_view::is_change_of(&archive, n));
                    // (one of our own operations is writing it right now: the file can even be unreadable part way through, and
                    // that operation reads the panes again itself when it is over)
                    if changed && !crate::archive_view::is_writing(&archive) {
                        crate::archive_view::forget(&archive);
                        let _ = tx.unbounded_send(None);
                    }
                });
                return watched.map_err(|e| watch_failed(&dir, &e)).ok();
            }
            let dir = path.clone();
            rf_win::watch::watch_dir_changes(&path, std::time::Duration::from_millis(150), move |ch| {
                // the changed names read from the disk here, on the watcher's own thread (in
                // order, off the UI thread); None: list the whole folder again
                let patch = (patchable && !ch.rescan && !ch.names.is_empty())
                    .then(|| ch.names.into_iter().map(|n| rf_win::stat_entry(&dir, &n).map(|e| (n, e))).collect::<Result<Vec<_>, _>>().ok())
                    .flatten();
                let _ = tx.unbounded_send(patch);
            })
            .map_err(|e| watch_failed(&path, &e))
            .ok()
        });
        self.watch_gen += 1;
        let generation = self.watch_gen;
        self._watch_task = Some(cx.spawn(async move |this, cx| {
            let Some(w) = setup.await else { return };
            let keep = this
                .update(cx, |v, _| {
                    if v.watch_gen == generation {
                        v._watch = Some(w);
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if !keep {
                return;
            }
            while let Some(patch) = rx.next().await {
                let r = this.update(cx, |v, cx| match patch {
                    Some(p) if !v.loading && v.soft_pending.is_none() && !v.is_search() => v.apply_patch(p, cx),
                    _ => v.soft_reload(cx),
                });
                if r.is_err() {
                    break;
                }
            }
        }));
    }

    pub(crate) fn selected_is_single_dir(&self) -> bool {
        // (Home's recent item, with rustyfiles' menu on it; and a selection left over where the rows are gone is read with `get`,
        // not by index)
        if let Some(p) = self.home_target() {
            return p.is_dir();
        }
        self.selected.len() == 1 && self.selected.iter().all(|&i| self.entries.get(i as usize).is_some_and(|e| e.is_dir()))
    }

    /// Settings › "rustyfiles' menu on Recent items" (issue 594): on Home, the recent item a click or a right click selected stands
    /// for the selection, so that the menu's commands (open, delete, copy, cut, properties, Windows' own) act on it. (Not "only with
    /// nothing selected": Home has no rows of its own, so a selection there is one left over from the folder before.)
    pub(crate) fn home_target(&self) -> Option<PathBuf> {
        if !matches!(self.location(), Location::Home) || !crate::settings::home_recent_own_menu() {
            return None;
        }
        self.home_selected.clone()
    }

    fn load_inner(&mut self, soft: bool, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.generation += 1;
        self._load_task = None;
        // a soft reload (watcher) keeps sizes and running walks; a real load starts over
        if !soft {
            self.hover_detail_target = None;
            self.hover_detail_serial += 1;
            self.props_reset();
            self.sel_duration_reset();
            self.sortx_reset();
            self.folder_sizes.clear();
            self.size_queue.clear();
            for (b, _) in self.size_batches.drain(..) {
                b.cancel();
            }
        }
        if soft {
            self.soft_pending = Some(Vec::new());
            self.soft_started = Instant::now();
        } else {
            self.nav_anim = None;
            self.soft_pending = None;
            self.entries.clear();
            self.entries_gen += 1;
            self.grouped_at = 0;
            self.photo_aspects.clear();
            self.parents.clear();
            self.shell_items.clear();
            self.shell_kept.clear();
            self.shell_title = None;
            self.shell_trail.clear();
            self.search_stage = None;
            self.visible.clear();
            // (issue 3669: the grouped rows belong to the old listing. Keeping them lets Photos read
            // visible indices that are already gone while the next folder loads)
            self.rows.clear();
            self.row_of_vi.clear();
            self.photo_layout = None;
            self.selected.clear();
            self.cursor = None;
            self.anchor = None;
            self.focus_walk = false;
            self.error = None;
            self.load_ms = None;
            self.back_row = None;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            // slow sources (offline share, FTP, big network folder): show a placeholder after a
            // moment instead of a blank pane; fast folders never see it
            self._slow_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SLOW_LOAD).await;
                let _ = this.update(cx, |v, cx| {
                    if v.loading {
                        cx.notify();
                    }
                });
            }));
        }

        if let Location::Library { file, .. } = self.location().clone() {
            self.library_save = self
                .places
                .read(cx)
                .libraries
                .iter()
                .find(|l| l.file == file)
                .and_then(|l| l.default_save.clone().or_else(|| l.folders.first().cloned()))
                .map(|d| (file.clone(), d));
            self.loading = true;
            self.load_started = Instant::now();
            let generation = self.generation;
            let cancel = self.cancel.clone();
            let (tx, mut rx) = mpsc::unbounded::<Msg>();
            std::thread::Builder::new()
                .name("rf-library".into())
                .spawn(move || {
                    let Some(lib) = rf_win::libraries::load(&file) else {
                        let _ = tx.unbounded_send(Msg::Done(Err("Kütüphane açılamadı".into())));
                        return;
                    };
                    if let Some(dir) = lib.default_save.clone().or_else(|| lib.folders.first().cloned()) {
                        let _ = tx.unbounded_send(Msg::LibrarySave(file.clone(), dir));
                    }
                    let mut total = 0usize;
                    let mut last_err = None;
                    for dir in &lib.folders {
                        let parent: Arc<std::path::Path> = dir.as_path().into();
                        let r = rf_win::list_dir(dir, 512, &|| cancel.load(Ordering::Relaxed), &mut |b| {
                            let ps = vec![parent.clone(); b.len()];
                            let _ = tx.unbounded_send(Msg::Hits(b, ps));
                        });
                        match r {
                            Ok(n) => total += n,
                            Err(e) => last_err = Some(e.to_string()),
                        }
                    }
                    let res = if total == 0 { last_err.map_or(Ok(0), Err) } else { Ok(total) };
                    let _ = tx.unbounded_send(Msg::Done(res));
                })
                .ok();
            self._load_task = Some(cx.spawn(async move |this, cx| {
                let mut msgs = Vec::new();
                while let Some(m) = rx.next().await {
                    msgs.push(m);
                }
                let _ = this.update(cx, |v, cx| v.apply(generation, msgs, cx));
            }));
            cx.notify();
            return;
        }
        if let Location::Shell { parsing, .. } = self.location().clone() {
            self.loading = true;
            self.load_started = Instant::now();
            let generation = self.generation;
            let cancel = self.cancel.clone();
            let (tx, mut rx) = mpsc::unbounded::<Msg>();
            std::thread::Builder::new()
                .name("rf-shell-list".into())
                .spawn(move || {
                    use rf_win::shellfolder as sf;
                    if let Some(n) = sf::display_name(&parsing) {
                        let _ = tx.unbounded_send(Msg::ShellName(n));
                    }
                    // the folders above it up to This PC (issue 221: in a phone's Camera folder the address bar said only "Camera")
                    let mut trail = Vec::new();
                    let mut at = parsing.clone();
                    while trail.len() < 12 && let Some(up) = sf::parent(&at) {
                        if up.parsing.eq_ignore_ascii_case(sf::THIS_PC) || up.fs_path.is_some() || !up.parsing.starts_with("::") {
                            break;
                        }
                        at = up.parsing.clone();
                        trail.push((up.name, up.parsing));
                    }
                    trail.reverse();
                    if !trail.is_empty() {
                        let _ = tx.unbounded_send(Msg::ShellTrail(trail));
                    }
                    let entries_of = |batch: &[sf::ShellChild]| -> Vec<Entry> {
                        batch
                            .iter()
                            .map(|c| {
                                let kind = if c.is_folder { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File };
                                Entry::new(&c.name, kind, c.size.unwrap_or(0), c.modified_ms.unwrap_or(0), c.created_ms.unwrap_or(0), 0)
                            })
                            .collect()
                    };
                    // Network: the computers found last time at once, while they are looked for again (issue 468)
                    let kept_file = parsing.eq_ignore_ascii_case(sf::NETWORK).then(|| crate::settings::local_data_dir().map(|d| d.join("network-last.txt"))).flatten();
                    if let Some(kept) = kept_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).map(|t| sf::from_lines(&t)).filter(|k| !k.is_empty()) {
                        let _ = tx.unbounded_send(Msg::ShellKept(entries_of(&kept), kept));
                    }
                    let mut found = Vec::new();
                    let r = sf::list(&parsing, &|| cancel.load(Ordering::Relaxed), &mut |batch| {
                        if kept_file.is_some() {
                            found.extend(batch.iter().cloned());
                        }
                        let _ = tx.unbounded_send(Msg::Shell(entries_of(&batch), batch));
                    });
                    if let Some(f) = kept_file.filter(|_| r.is_ok() && !cancel.load(Ordering::Relaxed)) {
                        let _ = std::fs::write(f, sf::to_lines(&found));
                    }
                    let _ = tx.unbounded_send(Msg::Done(r.map_err(|e| format!("{e:#}"))));
                })
                .ok();
            self._load_task = Some(cx.spawn(async move |this, cx| {
                while let Some(first) = rx.next().await {
                    let mut msgs = vec![first];
                    while let Ok(m) = rx.try_recv() {
                        msgs.push(m);
                    }
                    if this.update(cx, |v, cx| v.apply(generation, msgs, cx)).is_err() {
                        break;
                    }
                }
            }));
            cx.notify();
            return;
        }
        if let Location::Tag(id) = self.location().clone() {
            let paths = cx.global::<crate::tags::Tags>().0.paths_with(id);
            self.tag_paths = paths.clone();
            self.loading = true;
            self.load_started = Instant::now();
            let generation = self.generation;
            let (tx, mut rx) = mpsc::unbounded::<Msg>();
            std::thread::spawn(move || {
                #[cfg(windows)]
                use std::os::windows::fs::MetadataExt;
                let mut es = Vec::new();
                let mut ps: Vec<Arc<std::path::Path>> = Vec::new();
                for p in paths {
                    let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
                    let kind = if m.is_dir() { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File };
                    #[cfg(windows)]
                    let (size, mod_ms, cre_ms, attrs) = (
                        m.file_size(),
                        format::filetime_to_unix_ms(m.last_write_time()),
                        format::filetime_to_unix_ms(m.creation_time()),
                        m.file_attributes(),
                    );
                    #[cfg(not(windows))]
                    let (size, mod_ms, cre_ms, attrs) = {
                        let ms = |t: std::io::Result<std::time::SystemTime>| {
                            t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
                        };
                        (if m.is_dir() { 0 } else { m.len() }, ms(m.modified()), ms(m.created()), 0u32)
                    };
                    let (entry, parent) = tagged_hit(&p, kind, size, mod_ms, cre_ms, attrs);
                    es.push(entry);
                    ps.push(parent);
                }
                let n = es.len();
                let _ = tx.unbounded_send(Msg::Hits(es, ps));
                let _ = tx.unbounded_send(Msg::Done(Ok(n)));
            });
            self._load_task = Some(cx.spawn(async move |this, cx| {
                let mut msgs = Vec::new();
                while let Some(m) = rx.next().await {
                    msgs.push(m);
                }
                let _ = this.update(cx, |v, cx| v.apply(generation, msgs, cx));
            }));
            cx.notify();
            return;
        }
        // (a search with no folder, started on Home, has no path but is searched all the same: issue 377)
        let path = match self.location() {
            Location::Search { root, .. } => root.clone(),
            l => match l.path() {
                Some(p) => p.to_path_buf(),
                None => {
                    self.loading = false;
                    self.commit_nav_anim();
                    cx.notify();
                    return;
                }
            },
        };
        if !soft {
            self.loading = true;
            self.load_started = Instant::now();
        }
        let generation = self.generation;
        let cancel = self.cancel.clone();
        let (tx, mut rx) = mpsc::unbounded::<Msg>();
        if rf_win::ftp::is_ftp(&path) {
            let url = path.to_string_lossy().into_owned();
            std::thread::Builder::new()
                .name("rf-ftp".into())
                .spawn(move || {
                    let r = rf_win::ftp::list(&url).map(|es| {
                        let n = es.len();
                        let _ = tx.unbounded_send(Msg::Batch(es));
                        n
                    });
                    let _ = tx.unbounded_send(Msg::Done(r.map_err(|e| e.to_string())));
                })
                .ok();
        } else if rf_win::sftp::is_sftp(&path) {
            // (an error may be a question for the user: the server's key, or a password; see the Done below)
            let url = path.to_string_lossy().into_owned();
            std::thread::Builder::new()
                .name("rf-sftp-list".into())
                .spawn(move || {
                    let r = rf_win::sftp::list(&url).map(|es| {
                        let n = es.len();
                        let _ = tx.unbounded_send(Msg::Batch(es));
                        n
                    });
                    let _ = tx.unbounded_send(Msg::Done(r.map_err(|e| e.to_string())));
                })
                .ok();
        } else if let Some(server) = rf_win::network::server_root(&path) {
            std::thread::Builder::new()
                .name("rf-shares".into())
                .spawn(move || {
                    let r = rf_win::network::shares(&server).map(|list| {
                        let es: Vec<Entry> = list
                            .iter()
                            .map(|s| Entry::new(&s.name, if s.printer { rf_core::EntryKind::File } else { rf_core::EntryKind::Dir }, 0, 0, 0, if s.printer { 0 } else { 0x10 }))
                            .collect();
                        let n = es.len();
                        let _ = tx.unbounded_send(Msg::Batch(es));
                        n
                    });
                    let _ = tx.unbounded_send(Msg::Done(r.map_err(|e| e.to_string())));
                })
                .ok();
        } else if let Location::Search { root, query } = self.location().clone() {
            let include_hidden = self.filter.show_hidden;
            let use_index = cx.global::<crate::settings::Settings>().search_index;
            let max_results = cx.global::<crate::settings::Settings>().search_max_results.max(1);
            // "tag:Kırmızı" / "etiket:kırmızı": tagged items under this folder (Files' tag: query)
            let tag_paths: Option<Vec<PathBuf>> = {
                let lower = rf_core::entry::fold_case(&query);
                lower.strip_prefix("tag:").or_else(|| lower.strip_prefix("etiket:")).map(|expr| {
                    // "tag:kırmızı AND iş", "tag:kırmızı OR mavi NOT bitti" (left to right)
                    let store = &cx.global::<crate::tags::Tags>().0;
                    let with = |name: &str| -> Vec<PathBuf> {
                        store
                            .defs
                            .iter()
                            .filter(|d| rf_core::entry::fold_case(&d.name) == name || rf_core::entry::fold_case(&crate::i18n::td(&d.name)) == name)
                            .flat_map(|d| store.paths_with(d.id))
                            .filter(|p| p.starts_with(&root))
                            .collect()
                    };
                    let all = || -> Vec<PathBuf> { store.defs.iter().flat_map(|d| store.paths_with(d.id)).filter(|p| p.starts_with(&root)).collect() };
                    crate::tags::eval_query(&crate::tags::parse_query(expr), &with, &all)
                })
            };
            std::thread::Builder::new()
                .name("rf-search".into())
                .spawn(move || {
                    if let Some(paths) = tag_paths {
                        let mut es = Vec::new();
                        let mut ps: Vec<Arc<std::path::Path>> = Vec::new();
                        for p in paths {
                            #[cfg(windows)]
                            use std::os::windows::fs::MetadataExt;
                            let Ok(m) = std::fs::metadata(&p) else { continue };
                            let ms = |t: std::io::Result<std::time::SystemTime>| {
                                t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
                            };
                            let kind = if m.is_dir() { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File };
                            #[cfg(windows)]
                            let attrs = m.file_attributes();
                            #[cfg(not(windows))]
                            let attrs = 0u32;
                            let (entry, parent) = tagged_hit(&p, kind, if m.is_dir() { 0 } else { m.len() }, ms(m.modified()), ms(m.created()), attrs);
                            es.push(entry);
                            ps.push(parent);
                        }
                        let n = es.len();
                        let _ = tx.unbounded_send(Msg::Hits(es, ps));
                        let _ = tx.unbounded_send(Msg::Done(Ok(n)));
                        return;
                    }
                    // 1. our name index (milliseconds) when it covers this folder
                    let glob = query.contains(['*', '?']);
                    // What our own two searches read: "kind:video" as the list of that kind's extensions, so a search by kind
                    // works in every folder. Windows' search (step 2) gets the text as typed: it has its own "kind:".
                    let own = crate::search_kinds::expand(&query);
                    let mut seen: Option<std::collections::HashSet<String>> = None;
                    let mut found = 0usize;
                    let t_index = std::time::Instant::now();
                    let _ = tx.unbounded_send(Msg::Stage(SearchStage::Index));
                    // No folder (a search started on Home, issue 377): every drive our name index covers, and only that (there is no
                    // folder to ask Windows' search about or to walk).
                    if root.as_os_str().is_empty() {
                        let mut paths = Vec::new();
                        for (drive, state, _, _) in rf_win::indexer::status() {
                            if state == rf_win::indexer::State::Ready
                                && let Some(found) = rf_win::indexer::search(&own, &drive, include_hidden, max_results.saturating_sub(paths.len()))
                            {
                                paths.extend(found);
                            }
                        }
                        let n = send_index_hits(&paths, &tx, &cancel);
                        log::info!("search: \"{query}\" on every indexed drive: {n} hits in {:?}", t_index.elapsed());
                        let _ = tx.unbounded_send(Msg::Done(Ok(n)));
                        return;
                    }
                    // (Windows Search gave up on: the walk keeps saying so)
                    let mut windows_silent = false;
                    if let Some(paths) = rf_win::indexer::search(&own, &root, include_hidden, max_results) {
                        let looked_up = t_index.elapsed();
                        found = send_index_hits(&paths, &tx, &cancel);
                        log::info!("search: the index answered \"{query}\" in {} with {} hits ({looked_up:?} to find, {:?} with details)", root.display(), found, t_index.elapsed());
                        seen = Some(paths.iter().map(|p| p.to_string_lossy().to_lowercase()).collect());
                    }
                    // 2. Windows Search (names + contents + AQS) where the folder is indexed: with
                    //    our index, only what it adds (matches inside files)
                    // (both asked of Windows' search service, which can hang where it is broken or switched off: issue 67, "it just
                    // says loading": each answer is waited for only so long, then the disk is walked as where nothing is indexed)
                    let indexed = use_index && !glob && {
                        let r = root.clone();
                        within(Duration::from_secs(3), move || rf_win::wsearch::is_indexed(&r)).unwrap_or_else(|| {
                            log::warn!("search: Windows Search did not say in 3 s whether {} is indexed; walking instead", root.display());
                            false
                        })
                    };
                    if indexed {
                        let _ = tx.unbounded_send(Msg::Stage(SearchStage::Windows));
                        let tx2 = tx.clone();
                        let seen2 = seen.clone();
                        let (root2, query2, cancel2) = (root.clone(), query.clone(), cancel.clone());
                        // its own stop, so that a search that gives nothing for long can be left
                        let given_up = Arc::new(AtomicBool::new(false));
                        let given_up2 = given_up.clone();
                        let delivered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
                        let delivered2 = delivered.clone();
                        let (done_tx, done_rx) = std::sync::mpsc::channel();
                        let _ = std::thread::Builder::new().name("rf-wsearch".into()).spawn(move || {
                            let stop = || cancel2.load(Ordering::Relaxed) || given_up2.load(Ordering::Relaxed);
                            let r = rf_win::wsearch::search(&root2, &query2, max_results, &stop, &mut |hits| {
                                delivered2.fetch_add(hits.len().max(1), Ordering::Relaxed);
                                let mut es = Vec::with_capacity(hits.len());
                                let mut ps = Vec::with_capacity(hits.len());
                                for h in hits {
                                    if !include_hidden && h.entry.is_hidden() {
                                        continue;
                                    }
                                    if seen2.as_ref().is_some_and(|s| s.contains(&h.path.to_string_lossy().to_lowercase())) {
                                        continue;
                                    }
                                    let parent: Arc<std::path::Path> = h.path.parent().unwrap_or(&h.path).into();
                                    ps.push(parent);
                                    es.push(h.entry);
                                }
                                let _ = tx2.unbounded_send(Msg::Hits(es, ps));
                            });
                            let _ = done_tx.send(r.map(|n| n as usize).map_err(|e| format!("{e:#}")));
                        });
                        let started = std::time::Instant::now();
                        let r = loop {
                            match done_rx.recv_timeout(Duration::from_millis(250)) {
                                Ok(r) => break Some(r),
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break Some(Err("the Windows Search thread ended".into())),
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                            }
                            if cancel.load(Ordering::Relaxed) {
                                return;
                            }
                            if delivered.load(Ordering::Relaxed) == 0 && started.elapsed() >= WSEARCH_SILENCE {
                                given_up.store(true, Ordering::Relaxed);
                                let _ = tx.unbounded_send(Msg::Stage(SearchStage::WindowsSilent));
                                windows_silent = true;
                                log::warn!("search: Windows Search gave nothing for \"{query}\" in {} s; walking instead", WSEARCH_SILENCE.as_secs());
                                break None;
                            }
                        };
                        match r {
                            Some(Ok(n)) => {
                                let _ = tx.unbounded_send(Msg::Done(Ok(n + found)));
                                return;
                            }
                            Some(Err(e)) if seen.is_none() => log::warn!("index search failed, walking instead: {e}"),
                            Some(Err(e)) => log::warn!("Windows Search failed: {e}"),
                            None => {}
                        }
                    }
                    if seen.is_some() {
                        let _ = tx.unbounded_send(Msg::Done(Ok(found)));
                        return;
                    }
                    // 3. walking the disk
                    if !windows_silent {
                        let _ = tx.unbounded_send(Msg::Stage(SearchStage::Walk));
                    }
                    let q = rf_win::search::SearchQuery { root, pattern: own, include_hidden, max_results };
                    let tx2 = tx.clone();
                    let r = rf_win::search::search(&q, &|| cancel.load(Ordering::Relaxed), &mut |hits| {
                        let mut es = Vec::with_capacity(hits.len());
                        let mut ps = Vec::with_capacity(hits.len());
                        for h in hits {
                            let parent: Arc<std::path::Path> = h.path.parent().unwrap_or(&h.path).into();
                            ps.push(parent);
                            es.push(h.entry);
                        }
                        let _ = tx2.unbounded_send(Msg::Hits(es, ps));
                    });
                    let _ = tx.unbounded_send(Msg::Done(r.map(|s| s.hits as usize).map_err(|e| e.to_string())));
                })
                .ok();
        } else {
        let spec = (self.filter.clone(), self.sort, self.group, self.sort_then);
        // a folder another launch handed over is being read already, since its line arrived (launch_prefetch)
        let ahead = if soft { None } else { crate::launch_prefetch::take(&path) };
        std::thread::Builder::new()
            .name("rf-list".into())
            .spawn(move || {
                let tx2 = tx.clone();
                let mut all: Vec<Entry> = Vec::new();
                let r = match crate::archive_view::split(&path) {
                    // inside an archive: list its entries like a folder
                    // a protected archive asks for its password first (zip lists without one,
                    // but every open/copy would fail later)
                    Some((archive, inner)) => match crate::archive_view::password_gate(&archive) {
                        Some(wrong) => Err(format!("{}{}{}", crate::archive_view::PASSWORD_MARK, wrong as u8, archive.display())),
                        // an archive inside the archive is read from its copy (issue 2973) and
                        // asks for its own password when it has one
                        None => {
                            let (archive, inner) = crate::archive_view::resolved(archive, inner);
                            match crate::archive_view::password_gate(&archive) {
                                Some(wrong) => Err(format!("{}{}{}", crate::archive_view::PASSWORD_MARK, wrong as u8, archive.display())),
                                None => crate::archive_view::list_inside(&archive, &inner)
                                    .map(|es| {
                                        let n = es.len();
                                        all.extend(es.iter().cloned());
                                        let _ = tx2.unbounded_send(Msg::Batch(es));
                                        n
                                    })
                                    .map_err(|e| match crate::archive_view::password_problem(&e) {
                                        Some(wrong) => format!("{}{}{}", crate::archive_view::PASSWORD_MARK, wrong as u8, archive.display()),
                                        None => format!("{e:#}"),
                                    }),
                            }
                        }
                    },
                    None => match ahead {
                        Some((rx, ahead_cancel)) => crate::launch_prefetch::relay(rx, ahead_cancel, &|| cancel.load(Ordering::Relaxed), &mut |b| {
                            all.extend(b.iter().cloned());
                            let _ = tx2.unbounded_send(Msg::Batch(b));
                        }),
                        None => rf_win::list_dir(&path, 512, &|| cancel.load(Ordering::Relaxed), &mut |b| {
                            all.extend(b.iter().cloned());
                            let _ = tx2.unbounded_send(Msg::Batch(b));
                        })
                        .map_err(|e| e.to_string()),
                    },
                };
                // A network folder refused for want of a sign in (issue 2294 and issue 2587 for an admin share): Windows shows its
                // own sign in window once as Explorer does and the folder is read again.
                let r = match r {
                    Err(e)
                        if !soft && !cancel.load(Ordering::Relaxed) && rf_win::network::sign_in_wanted(&path, &e) && rf_win::localized::is_network(&path) =>
                    {
                        match rf_win::network::sign_in_place(&path) {
                            Some(place) if rf_win::network::sign_in(&place) => rf_win::list_dir(&path, 512, &|| cancel.load(Ordering::Relaxed), &mut |b| {
                                all.extend(b.iter().cloned());
                                let _ = tx2.unbounded_send(Msg::Batch(b));
                            })
                            .map_err(|e| e.to_string()),
                            _ => Err(e),
                        }
                    }
                    r => r,
                };
                // (a sort by tag or path is made from ranks the view makes after the listing: a by-name view
                // made here would be thrown away)
                if r.is_ok() && !cancel.load(Ordering::Relaxed) && !spec.1.key.needs_ranks() {
                    let _ = tx.unbounded_send(Msg::View(compute_view(&all, &spec.0, spec.1, spec.3, spec.2, None)));
                }
                let _ = tx.unbounded_send(Msg::Done(r.map_err(|e| e.to_string())));
            })
            .ok();
        }

        self._load_task = Some(cx.spawn(async move |this, cx| {
            while let Some(first) = rx.next().await {
                let mut msgs = vec![first];
                while let Ok(m) = rx.try_recv() {
                    msgs.push(m);
                }
                let alive = this.update(cx, |v, cx| v.apply(generation, msgs, cx)).is_ok();
                if !alive {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn apply(&mut self, generation: u64, msgs: Vec<Msg>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        if self.soft_pending.is_some() {
            self.apply_soft(msgs, cx);
            return;
        }
        let mut done = false;
        let mut view = None;
        for m in msgs {
            match m {
                Msg::View(v) => view = Some(v),
                Msg::Batch(b) => {
                    self.entries.extend(b);
                    self.entries_gen += 1;
                }
                Msg::Hits(es, ps) => {
                    self.entries.extend(es);
                    self.entries_gen += 1;
                    self.parents.extend(ps);
                }
                Msg::Shell(es, items) => {
                    for (e, item) in es.into_iter().zip(items) {
                        // (already shown from the kept list: now it is found again)
                        if self.shell_kept.remove(&item.parsing) {
                            continue;
                        }
                        self.entries.push(e);
                        self.shell_items.push(item);
                    }
                    self.entries_gen += 1;
                }
                Msg::ShellKept(es, items) => {
                    self.shell_kept.extend(items.iter().map(|c| c.parsing.clone()));
                    self.entries.extend(es);
                    self.entries_gen += 1;
                    self.shell_items.extend(items);
                }
                Msg::ShellName(n) => self.shell_title = Some(n),
                Msg::ShellTrail(t) => self.shell_trail = t,
                Msg::Stage(s) => self.search_stage = Some(s),
                Msg::LibrarySave(file, dir) => self.library_save = Some((file, dir)),
                Msg::Done(r) => {
                    done = true;
                    self.loading = false;
                    // (grouped by tag: the new listing's folders' Windows tags, issue 655)
                    self.read_windows_tags(cx);
                    // what the kept list showed and the new listing did not find is gone now (not when the listing failed or stopped)
                    if r.is_ok() && !self.shell_kept.is_empty() && !self.cancel.load(Ordering::Relaxed) {
                        let gone = std::mem::take(&mut self.shell_kept);
                        let keep: Vec<bool> = self.shell_items.iter().map(|c| !gone.contains(&c.parsing)).collect();
                        let mut k = keep.iter();
                        self.shell_items.retain(|_| *k.next().unwrap_or(&true));
                        let mut k = keep.iter();
                        self.entries.retain(|_| *k.next().unwrap_or(&true));
                        self.entries_gen += 1;
                    }
                    self.measure_all_for_size_sort(cx);
                    self.search_stage = None;
                    self.apply_adaptive();
                    self.load_ms = Some(self.load_started.elapsed().as_millis());
                    if trace_live() {
                        log::info!("live: listed {} entries in {} ms", self.entries.len(), self.load_started.elapsed().as_millis());
                    }
                    if let Err(e) = r {
                        if let Some(rest) = e.strip_prefix(crate::archive_view::PASSWORD_MARK) {
                            // "<0|1><archive path>": ask the workspace to prompt for it
                            let wrong = rest.starts_with('1');
                            let archive = PathBuf::from(&rest[1..]);
                            self.error = Some(t!("Bu arşiv parola ile korunuyor").to_string());
                            cx.emit(FolderEvent::NeedPassword(archive, wrong));
                        } else if let Some(q) = rf_win::sftp::Question::decode(&e) {
                            // an SFTP server's key to trust, or a password to type: the workspace asks, then lists again (issue 1379)
                            self.error = Some(t!("SFTP server is waiting for an answer").to_string());
                            cx.emit(FolderEvent::SftpQuestion(q));
                        } else if e != "İptal edildi" {
                            let no_media = rf_win::ListError::is_no_media_text(&e);
                            self.error = Some(e);
                            if !no_media {
                                self.offer_bitlocker_unlock(cx);
                            }
                        }
                    }
                }
            }
        }
        // Small folders: keep fully sorted while streaming. Huge folders: append now, sort once at the end.
        if done && self.try_install_view(view) {
            // sorted on the listing thread
        } else if done || self.entries.len() <= 20_000 {
            self.rebuild_visible();
        } else if self.group != GroupBy::None {
            // A rebuild sorts and groups everything, so one per batch would freeze the window: rebuild when the count has
            // doubled. The listing thread's sorted view replaces it at the end.
            if self.entries.len() >= self.grouped_at * 2 {
                self.grouped_at = self.entries.len();
                self.rebuild_visible();
            }
        } else {
            let start = self.visible.len() as u32;
            self.visible.extend(start..self.entries.len() as u32);
        }
        if done {
            self.resort_for_sizes(cx);
            self.refresh_overlays(cx);
            self.apply_reselect(cx);
            // a sort by tag or path makes its ranks now that the listing is complete
            self.sortx_ensure(cx);
            self.restore_layout_properties(cx);
        }
        if self.pending_nav_anim.is_some() && (done || !self.visible.is_empty()) {
            self.commit_nav_anim();
        }
        cx.notify();
    }

    fn apply_reselect(&mut self, cx: &mut Context<Self>) {
        if self.bg_menu_after_load.as_ref().is_some_and(|(d, _)| *self.location() == Location::Path(d.clone()))
            && let Some((_, h)) = self.bg_menu_after_load.take()
        {
            self.selected.clear();
            let me = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = h.update(cx, |_, window, cx| me.update(cx, |v, cx| v.show_context_menu(true, window, cx)));
            });
        }
        if let Some((names, until)) = self.reselect_many.take() {
            let want: HashSet<&str> = names.iter().map(String::as_str).collect();
            let found: Vec<usize> = self.visible.iter().enumerate().filter(|&(_, &i)| want.contains(&*self.entries[i as usize].name)).map(|(vi, _)| vi).collect();
            if !found.is_empty() {
                self.selected.clear();
                for &vi in &found {
                    self.selected.insert(self.visible[vi]);
                }
                self.cursor = found.first().copied();
                self.anchor = found.first().copied();
                self.focus_walk = false;
                let line = self.scroll_line(found[0]);
                self.scroll.scroll_to_item(line, ScrollStrategy::Center);
                cx.notify();
            }
            // keep waiting for the rest while the watcher catches up
            if found.len() < want.len() && Instant::now() < until {
                self.reselect_many = Some((names, until));
            }
        }
        // (the listing no longer holds the old name of a rename that was under way: it landed, and the rows show their own names)
        if let Some((old, _)) = &self.renamed
            && !self.entries.iter().any(|e| *e.name == **old)
        {
            self.renamed = None;
        }
        // An item just renamed is selected again once it is listed under its new name, but not when the user has gone on: Tab opened
        // the next item's rename box, or a click selected another item (issue 1123: the listing of the rename came a moment later and
        // took the selection back, which closed the next box and moved the cursor back to the renamed item).
        if std::mem::take(&mut self.reselect_renamed)
            && let Some(name) = self.reselect.as_deref()
            && (self.renaming.is_some() || (!self.selected.is_empty() && !self.selected.iter().any(|&i| self.entries.get(i as usize).is_some_and(|e| &*e.name == name))))
        {
            self.reselect = None;
        }
        if let Some(name) = self.reselect.take() {
            // A drive selected from HyperIsland is identified by its root, independent of its label.
            let drive = self.location().is_this_pc() && Path::new(&name).is_absolute();
            if let Some(vi) = self.visible.iter().position(|&i| {
                if drive {
                    self.shell_items.get(i as usize).and_then(|item| item.fs_path.as_deref()) == Some(Path::new(&name))
                } else {
                    &*self.entries[i as usize].name == name
                }
            }) {
                self.select_only(vi);
                let place = self.place_row.take().filter(|(n, _)| *n == name && self.view_mode == ViewMode::Details && !self.grouped());
                if let Some((_, from_top)) = place {
                    // back where the row was on the screen (`row_memory`); a later size re-sort keeps it there (`size_resort_anchor`)
                    self.col_carry = None;
                    self.center_reselect = false;
                    self.back_row = Some(name.clone());
                    // (the listing's "back to the top" may still wait for the next frame, and it would undo this: Discord, Back sorted by
                    // size landed at the top now and then, when the listing came before that frame was drawn)
                    self.scroll.0.borrow_mut().deferred_scroll_to_item = None;
                    self.put_row_at(self.visible[vi], from_top);
                } else {
                    // (after a click in another column the list starts where that column stood, so the item does not jump)
                    if let Some(y) = self.col_carry.take() {
                        let base = self.scroll.0.borrow().base_handle.clone();
                        let mut o = base.offset();
                        o.y = y;
                        base.set_offset(o);
                    }
                    let strategy = if std::mem::take(&mut self.center_reselect) { ScrollStrategy::Center } else { ScrollStrategy::Nearest };
                    let line = self.scroll_line(vi);
                    self.scroll.scroll_to_item(line, strategy);
                    if self.view_mode == ViewMode::Grid && self.grid_style == GridStyle::List {
                        self.list_reveal = Some(name.clone());
                    }
                }
                if std::mem::take(&mut self.rename_after_load) {
                    self.pending_rename = true;
                }
                if let Some(h) = self.menu_after_load.take() {
                    let me = cx.entity().downgrade();
                    cx.defer(move |cx| {
                        let _ = h.update(cx, |_, window, cx| me.update(cx, |v, cx| v.show_context_menu(false, window, cx)));
                    });
                }
            } else if self.rename_after_load {
                // not there yet (watcher lag) — keep waiting for the next refresh
                self.reselect = Some(name);
            } else {
                // (the folder one came out of is gone: nothing to bring to the middle, now or at a later selection)
                self.center_reselect = false;
            }
        } else if !self.visible.is_empty()
            && let Some((dir, y)) = self.place_back.take()
            && self.location().path() == Some(dir.as_path())
        {
            // back in a folder with nothing to select in it: where the list stood (see `return_to_place`). In Details by the row that
            // stood there (`row_memory`), as the rows may be in another order now (sorted by size, the sizes come again); a later size
            // re-sort keeps that row in place (`size_resort_anchor`). By the pixels when the row is gone or in other layouts.
            let row = self
                .place_row
                .take()
                .filter(|_| self.view_mode == ViewMode::Details && !self.grouped())
                .and_then(|(name, at)| self.visible.iter().copied().find(|&ei| *self.entries[ei as usize].name == *name).map(|ei| (ei, at)));
            if let Some((ei, at)) = row {
                self.back_row = Some(self.entries[ei as usize].name.to_string());
                self.scroll.0.borrow_mut().deferred_scroll_to_item = None;
                self.put_row_at(ei, at);
            } else {
                // (the listing's own "back to the top" may still wait for the next frame: it would undo this)
                self.scroll.0.borrow_mut().deferred_scroll_to_item = None;
                let base = self.scroll.0.borrow().base_handle.clone();
                let mut o = base.offset();
                o.y = y;
                base.set_offset(o);
            }
        }
        if let Some(file) = self.open_after_load.take() {
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned());
            if self.location().path() == file.parent() && let Some(name) = name {
                match self.visible.iter().position(|&i| *self.entries[i as usize].name == *name) {
                    Some(vi) => {
                        self.select_only(vi);
                        let line = self.scroll_line(vi);
                        self.scroll.scroll_to_item(line, ScrollStrategy::Center);
                        let ei = self.visible[vi];
                        self.open_entry(ei, cx);
                    }
                    // not listed (a hidden file with hidden files off): it is still the file that was typed
                    None => open_in_background(file, cx),
                }
            }
        }
        // in the columns layout a folder is entered on its first item, as in yazi (issue 51: "When entering a folder, you first have
        // to press down on the arrow keys to focus on the top entry"): Right goes on into it at once.
        // Skipped when the folder was activated by clicking its empty space (issue 857).
        if self.view_mode == ViewMode::Columns && self.cursor.is_none() && self.reselect.is_none() && !self.loading {
            let skip = self.col_no_autoselect.take().is_some_and(|d| self.location().path() == Some(d.as_path()));
            if !skip && !self.visible.is_empty() {
                self.select_only(0);
            }
        }
        let _ = cx;
    }

    fn apply_soft(&mut self, msgs: Vec<Msg>, cx: &mut Context<Self>) {
        let mut done = false;
        let mut view = None;
        for m in msgs {
            match m {
                Msg::View(v) => view = Some(v),
                Msg::Batch(b) => {
                    if let Some(p) = self.soft_pending.as_mut() {
                        p.extend(b)
                    }
                }
                Msg::Hits(..) | Msg::Shell(..) | Msg::ShellKept(..) | Msg::ShellName(_) | Msg::ShellTrail(_) | Msg::Stage(_) | Msg::LibrarySave(..) => {}
                // A server that does not answer has not become an empty folder: the hard load says what is wrong, or asks for the
                // password, as it did when a paste read the folder again itself (issue 3412).
                Msg::Done(Err(_)) if self.location().path().is_some_and(|p| rf_win::ftp::is_remote(p)) => {
                    self.load(cx);
                    return;
                }
                Msg::Done(Err(e)) if e.contains("bulunamadı") => {
                    // The folder we are showing was deleted/renamed away: step up.
                    self.soft_pending = None;
                    if let Some(parent) = self.location().parent() {
                        self.navigate(parent, cx);
                    }
                    return;
                }
                Msg::Done(_) => done = true,
            }
        }
        if !done {
            return;
        }
        let Some(new_entries) = self.soft_pending.take() else { return };
        self.swap_in(new_entries, view, None, None, cx);
    }

    /// Changed entries read from the disk (the folder watcher): `found` is each changed name
    /// with what is there now (None: gone). The rest of the listing is kept; the sort order is
    /// patched too (no relisting, no sort: a file added to a 100,000-file folder costs a pass).
    fn apply_patch(&mut self, found: Vec<(String, Option<Entry>)>, cx: &mut Context<Self>) {
        if self.git.is_some() {
            self.refresh_git_soon(cx);
        }
        // (a sort by tag keeps the ranks of the changed files, so that a modified tagged file stays where it was)
        let old_ranks = self.sortx_fresh_ranks();
        let old_n = self.entries.len();
        let EntryPatch { fresh, remap, kept, gone_ranks } = patch_entries(&self.entries, found, old_ranks.as_deref().map(|r| r.as_slice()));
        let sorted = match &self.sorted_cache {
            // (a sort by tag or path has its ranks by entry index: the order is made again, not patched)
            Some((sort, generation, s)) if *sort == self.sort && *generation == self.entries_gen && s.len() == old_n && !sort.key.needs_ranks() => {
                let mut v: Vec<u32> = s.iter().filter_map(|&i| Some(remap[i as usize]).filter(|&j| j != u32::MAX)).collect();
                for j in kept..fresh.len() {
                    let pos = v.partition_point(|&x| self.sort.compare_then(&self.sort_then, &fresh[x as usize], &fresh[j]) == std::cmp::Ordering::Less);
                    v.insert(pos, j as u32);
                }
                Some(v)
            }
            // a sort by tag or path: the order is patched from the ranks of the old entries (the new ones
            // come in by their rank) instead of sorted again on this thread; new ranks are made right after
            Some((sort, generation, s)) if *sort == self.sort && *generation == self.entries_gen && s.len() == old_n && sort.key.needs_ranks() => {
                old_ranks.as_ref().map(|r| {
                    rf_core::sortkeys::patch_ranked(&self.sort, &fresh, kept, s, &remap, r, |e| {
                        gone_ranks.get(folded(&e.name, &mut String::new())).copied().unwrap_or(rf_core::sortkeys::NO_RANK)
                    })
                })
            }
            _ => None,
        };
        self.soft_started = Instant::now();
        self.swap_in(fresh, None, sorted, Some((&remap, kept)), cx);
    }

    /// Puts a new listing of the same folder in place, keeping the selection, the cursor and a
    /// rename by name. `sorted`: the new entries' sort order when already known.
    ///
    /// `patched`: how the new entries came from the old ones (`apply_patch`): the new index of each old one and how many of the new
    /// ones are old ones, the rest being new or changed.
    fn swap_in(&mut self, new_entries: Vec<Entry>, view: Option<View>, sorted: Option<Vec<u32>>, patched: Option<(&[u32], usize)>, cx: &mut Context<Self>) {
        let (was_selected, applying) = (self.selected.len(), Instant::now());
        let old_selected: Vec<u32> = if patched.is_some() { self.selected.iter().copied().collect() } else { Vec::new() };
        let selected_names: HashSet<Arc<str>> =
            self.selected.iter().map(|&i| self.entries[i as usize].name.clone()).collect();
        let cursor_name = self.cursor.and_then(|c| self.visible.get(c)).map(|&i| self.entries[i as usize].name.clone());
        let anchor_name = self.anchor.and_then(|a| self.visible.get(a)).map(|&i| self.entries[i as usize].name.clone());
        let renaming_name = self.renaming.as_ref().map(|(i, _)| self.entries[*i as usize].name.clone());
        // (a grouping by a property keeps each file's group by name until the groups are made again)
        self.props_before_swap();
        // (a patched order needs no carried ranks: it is installed as it is)
        if sorted.is_none() {
            self.sortx_before_swap();
        }
        self.entries = new_entries;
        self.entries_gen += 1;
        // A watcher patch or reload updated this folder; drop any cached side-column copy so going back to its parent shows the new list (issue 3818).
        if let Some(dir) = self.location().path().map(Path::to_path_buf) {
            self.forget_column(&dir);
        }
        self.refresh_overlays_soon(cx);
        if let Some(s) = sorted {
            self.sorted_cache = Some((self.sort, self.entries_gen, Arc::new(s)));
        }
        if !self.try_install_view(view) {
            self.rebuild_visible();
        }
        // measured folder sizes go back into the fresh entries (before the cursor is placed)
        self.resort_for_sizes(cx);
        self.selected = match patched {
            // (no name of the whole list is hashed: the old items are followed by their index, only the new ones are looked up by name)
            Some((remap, kept)) => old_selected
                .iter()
                .filter_map(|&i| remap.get(i as usize).copied().filter(|&j| j != u32::MAX))
                .chain((kept..self.entries.len()).filter(|&j| selected_names.contains(&self.entries[j].name)).map(|j| j as u32))
                .collect(),
            None => self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| selected_names.contains(&e.name))
                .map(|(i, _)| i as u32)
                .collect(),
        };
        self.focus_walk = false;
        if trace_live() {
            log::info!(
                "live: update of {} entries, relisted in {} ms, applied in {} ms; selected {} of {}, cursor {:?}",
                self.entries.len(),
                self.soft_started.elapsed().as_millis(),
                applying.elapsed().as_millis(),
                self.selected.len(),
                was_selected,
                self.cursor
            );
        }
        // the cursor's file renamed or deleted in the background: keep the place, not lose it
        let old_cursor = self.cursor;
        self.cursor = cursor_name
            .and_then(|n| self.visible.iter().position(|&i| self.entries[i as usize].name == n))
            .or_else(|| old_cursor.filter(|_| !self.visible.is_empty()).map(|c| c.min(self.visible.len() - 1)));
        let old_anchor = self.anchor;
        self.anchor = anchor_name
            .and_then(|n| self.visible.iter().position(|&i| self.entries[i as usize].name == n))
            .or_else(|| old_anchor.filter(|_| !self.visible.is_empty()).map(|a| a.min(self.visible.len() - 1)));
        if let Some(n) = renaming_name {
            match self.entries.iter().position(|e| e.name == n) {
                Some(i) => {
                    if let Some(r) = self.renaming.as_mut() {
                        r.0 = i as u32
                    }
                }
                None => {
                    self.renaming = None;
                    self._rename_sub = None;
                }
            }
        }
        self.rebind_multi_after_swap();
        self.apply_reselect(cx);
        // a sort or grouping by a property column is made again for the new entries
        self.props_entries_changed(cx);
        self.sortx_ensure(cx);
        cx.notify();
    }

    /// [`Self::rebuild_visible`] for a change of the sort (a header click, the Sort menu, Folders first). A big folder's new order is
    /// made on a background thread and the old order stays on the screen until it is ready: sorting 100,000 names took about 130 ms
    /// of a frozen window. A result that comes after the user did anything that makes another view is dropped (`view_job`).
    fn rebuild_after_sort(&mut self, cx: &mut Context<Self>) {
        let cached = matches!(&self.sorted_cache, Some((sort, generation, s)) if *sort == self.sort && *generation == self.entries_gen && s.len() == self.entries.len());
        if !sort_click_off_thread(self.loading, self.entries.len(), self.group, self.sort) || cached {
            self.rebuild_visible();
            return;
        }
        self.view_job += 1;
        let (job, entries_gen) = (self.view_job, self.entries_gen);
        let (entries, filter, sort, then, group) = (self.entries.clone(), self.filter.clone(), self.sort, self.sort_then, self.group);
        self.view_task = Some(cx.spawn(async move |this, cx| {
            let view = cx.background_spawn(async move { compute_view(&entries, &filter, sort, then, group, None) }).await;
            let _ = this.update(cx, |v, cx| {
                // (something newer made a view meanwhile: this one is old)
                if v.view_job != job {
                    return;
                }
                // The entries changed meanwhile only when a folder's size was measured (the count is checked with the view): an order
                // that does not read sizes is still right. Otherwise it is made again here, as it was before it moved off the thread.
                let same = v.entries_gen == entries_gen || !sort_reads_size(sort, then, group);
                if !(same && v.try_install_view(Some(view))) {
                    v.rebuild_visible();
                }
                cx.notify();
            });
        }));
    }

    fn rebuild_visible(&mut self) {
        let view = {
            let tags = self.tag_snap.clone();
            let win = self.win_tags.clone();
            let group = self.group;
            let key = |i: u32| -> (u32, String) {
                match group {
                    GroupBy::Tag => self
                        .path_of(i)
                        .and_then(|p| tags.get(&p).cloned().or_else(|| win.get(&p).map(|t| (u32::MAX - 1, t.clone()))))
                        .unwrap_or((u32::MAX, "Etiketsiz".into())),
                    GroupBy::Property => self.props_group_key(i),
                    _ => (
                        0,
                        self.parent_of(i)
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_else(|| self.shell_title.clone().unwrap_or_else(|| self.location().title())),
                    ),
                }
            };
            let extra: Extra = if group.needs_extra() { Some(&key) } else { None };
            match &self.sorted_cache {
                // the same entries in the same order: only the filter or grouping changed
                Some((sort, generation, sorted)) if *sort == self.sort && *generation == self.entries_gen && sorted.len() == self.entries.len() => {
                    view_from_sorted(&self.entries, sorted.clone(), &self.filter, self.sort, self.sort_then, self.group, extra)
                }
                _ => {
                    // (ranks for a sort by tag or path; None for every other key)
                    let ranks = self.sortx_ranks();
                    compute_view_ranked(&self.entries, &self.filter, self.sort, self.sort_then, self.group, extra, ranks.as_deref().map(|r| r.as_slice()))
                }
            }
        };
        self.install_view(view);
    }

    /// Path → (order, name) of the first tag of every tagged item (for grouping by tag).
    /// Reads the Windows tags of this listing's folders (issue 655), off the UI thread, and groups again once they are in. Only folders
    /// Explorer has customised can have them (a customised folder is marked read-only or system, which is how Explorer finds its
    /// `desktop.ini`), so only theirs are read.
    fn read_windows_tags(&mut self, cx: &mut Context<Self>) {
        const READ_ONLY: u32 = 0x1;
        const SYSTEM: u32 = 0x4;
        if self.group != GroupBy::Tag {
            return;
        }
        let dirs: Vec<PathBuf> = (0..self.entries.len() as u32)
            .filter(|&i| self.entries[i as usize].is_dir() && self.entries[i as usize].attrs & (READ_ONLY | SYSTEM) != 0)
            .filter_map(|i| self.path_of(i))
            .take(5_000)
            .collect();
        if dirs.is_empty() {
            if !self.win_tags.is_empty() {
                self.win_tags = Default::default();
            }
            return;
        }
        let task = cx.background_spawn(async move {
            dirs.into_iter()
                .filter_map(|d| {
                    let bytes = std::fs::read(d.join("desktop.ini")).ok()?;
                    let first = rf_core::wintags::folder_tags(&rf_core::wintags::ini_text(&bytes)).into_iter().next()?;
                    Some((d, first))
                })
                .collect::<std::collections::HashMap<_, _>>()
        });
        cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |v, cx| {
                if v.group == GroupBy::Tag && *v.win_tags != found {
                    v.win_tags = Arc::new(found);
                    v.rebuild_visible();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_tag_snap(&mut self, cx: &App) {
        let store = &cx.global::<crate::tags::Tags>().0;
        let mut map = std::collections::HashMap::new();
        for (order, d) in store.defs.iter().enumerate() {
            for p in store.paths_with(d.id) {
                map.entry(p).or_insert((order as u32, d.name.clone()));
            }
        }
        self.tag_snap = Arc::new(map);
    }

    /// How far the download behind an unfinished file (`.hdpart`) is, while HyperDownload's card follows it.
    fn part_frac(&self, ei: u32) -> Option<f32> {
        let name = &self.entries.get(ei as usize)?.name;
        if !is_hyperdownload_part(name) {
            return None;
        }
        let f = crate::hyperdownload::part_progress(&self.path_of(ei)?)?;
        self.parts_shown.set(true);
        Some(f)
    }

    /// Whether the folder is shown in groups (Details or Grid with a grouping): the "all groups" button and key apply.
    pub fn has_groups(&self) -> bool {
        matches!(self.view_mode, ViewMode::Details | ViewMode::Grid) && self.rows.iter().any(|r| matches!(r, Row::Header(..)))
    }

    /// Whether every group is folded.
    pub fn all_groups_folded(&self) -> bool {
        let mut headers = self.rows.iter().filter_map(|r| if let Row::Header(label, _) = r { Some(label) } else { None }).peekable();
        headers.peek().is_some() && headers.all(|l| self.collapsed.contains(l.as_ref()))
    }

    /// Folds every group, or opens them all again when all are folded (issue 181: "collapse them all at once and then expand the
    /// ones you are interested in").
    pub fn toggle_all_groups(&mut self, cx: &mut Context<Self>) {
        if !self.has_groups() {
            return;
        }
        if self.all_groups_folded() {
            self.collapsed.clear();
        } else {
            let labels: Vec<String> = self.rows.iter().filter_map(|r| if let Row::Header(label, _) = r { Some(label.to_string()) } else { None }).collect();
            self.collapsed.extend(labels);
        }
        self.rebuild_visible();
        cx.notify();
    }

    fn select_group(&mut self, label: &str, cx: &mut Context<Self>) {
        if self.collapsed.remove(label) {
            self.rebuild_visible();
        }
        if let Some((first, last)) = group_span(&self.rows, label) {
            self.cursor = Some(select_between(&mut self.selected, &self.visible, first, last));
            self.anchor = Some(first);
            self.focus_walk = false;
        }
        cx.notify();
    }

    fn group_arrow(&self, label: &SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let folded = self.collapsed.contains(label.as_ref());
        let key = label.clone();
        div().id("fold-group")
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.toggle_group(key.as_ref(), cx);
            }))
            .child(Icon::new(if folded { L::ChevronRight } else { L::ChevronDown }).size(px(12.)))
    }

    /// Only the arrow folds the group (issue 2353).
    fn toggle_group(&mut self, label: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(label) {
            self.collapsed.insert(label.to_string());
        }
        self.rebuild_visible();
        cx.notify();
    }

    /// Uses a view computed elsewhere if it still matches the current entries and settings.
    fn try_install_view(&mut self, view: Option<View>) -> bool {
        match view {
            // (a grouping that needs the tag store or the parents was not computed off this thread)
            Some(v) if v.len == self.entries.len() && v.spec == (self.filter.clone(), self.sort, self.group, self.sort_then) && !self.group.needs_extra() => {
                self.install_view(v);
                true
            }
            _ => false,
        }
    }

    fn install_view(&mut self, view: View) {
        // (installed only when it matches the current entries: see try_install_view)
        let cursor_at = self.cursor.map(|c| (c, self.visible.get(c).copied()));
        let anchor_at = self.anchor.map(|a| (a, self.visible.get(a).copied()));
        self.sorted_cache = Some((view.spec.1, self.entries_gen, view.sorted));
        // (a sort still being made off the thread is older than this view now)
        self.view_job += 1;
        self.view_task = None;
        self.view_gen += 1;
        self.rows = view.rows;
        self.row_of_vi = view.row_of_vi;
        self.visible = view.visible;
        // folded groups: their header stays, their items are not in the list
        if !self.collapsed.is_empty() && !self.rows.is_empty() && matches!(self.view_mode, ViewMode::Details | ViewMode::Grid) {
            let (mut rows, mut row_of_vi, mut visible) = (Vec::with_capacity(self.rows.len()), Vec::new(), Vec::new());
            let mut hide = false;
            for r in std::mem::take(&mut self.rows) {
                match r {
                    Row::Header(label, n) => {
                        hide = self.collapsed.contains(label.as_ref());
                        rows.push(Row::Header(label, n));
                    }
                    Row::Item(vi) if !hide => {
                        row_of_vi.push(rows.len());
                        rows.push(Row::Item(visible.len()));
                        visible.push(self.visible[vi]);
                    }
                    Row::Item(_) => {}
                }
            }
            (self.rows, self.row_of_vi, self.visible) = (rows, row_of_vi, visible);
        }
        // Never act on items the user can't see (filtered out / hidden).
        if !self.selected.is_empty() {
            let vis: HashSet<u32> = self.visible.iter().copied().collect();
            self.selected.retain(|e| vis.contains(e));
        }
        self.cursor = remapped_place(cursor_at, &self.visible);
        self.anchor = remapped_place(anchor_at, &self.visible);
        if self.cursor.is_none() {
            self.focus_walk = false;
        }
    }

    pub fn set_group(&mut self, g: GroupBy, cx: &mut Context<Self>) {
        self.props_drop_group();
        self.group = g;
        // a grouping chosen in Photos is the user's own (issue 3848): None stays off on the way back in,
        // and a Month picked by hand is no longer the one Photos put on, so leaving Photos keeps it
        if self.photos() {
            self.photo_group_off = g == GroupBy::None;
            if g != GroupBy::None {
                self.photo_group = false;
            }
        }
        self.collapsed.clear();
        if g == GroupBy::Tag {
            self.refresh_tag_snap(cx);
            self.read_windows_tags(cx);
        }
        self.rebuild_visible();
        self.remember_layout(cx);
        cx.notify();
    }

    fn layout_now(&self) -> crate::layouts::FolderLayout {
        let property_sort = self.props.stored_sort();
        crate::layouts::FolderLayout {
            view: match self.view_mode {
                ViewMode::Details => 0,
                ViewMode::Grid => match self.grid_style {
                    GridStyle::Tiles => 1,
                    GridStyle::Cards => 3,
                    GridStyle::List => 4,
                    GridStyle::Photos => 5,
                },
                ViewMode::Columns => 2,
            },
            sort: self.sort.key,
            desc: property_sort.as_ref().map_or(self.sort.dir, |(_, dir)| *dir) == SortDir::Desc,
            dirs_first: self.sort.dirs_first,
            files_first: self.sort.files_first,
            row_size: self.row_size,
            grid_size: self.grid_size,
            group: self.group.index(),
            then: self.sort_then,
            // a property sort or group the folder was opened with is restored once the listing
            // is in: until then it is only pending, and saving the layout now (a size or view
            // change while the folder loads) must not erase it from the file (issue 2650)
            sort_property: property_sort.map(|(name, _)| name).or_else(|| self.pending_layout_properties.as_ref().and_then(|(sort, _)| sort.clone())),
            group_property: self.props.stored_group().or_else(|| self.pending_layout_properties.as_ref().and_then(|(_, group)| group.clone())),
            photo_group_off: self.photo_group_off,
        }
    }

    /// "Make this the default for all folders": the folder's view, sort and grouping become the
    /// Settings defaults (folders with their own remembered layout keep it).
    pub fn make_layout_default(&mut self, cx: &mut Context<Self>) {
        use crate::settings::DefaultView;
        let l = self.layout_now();
        let group = GroupBy::ALL[GroupBy::from_index(l.group).index() as usize].1.to_string();
        crate::settings::update(cx, move |s| {
            s.default_view = match l.view {
                1 => DefaultView::Grid,
                3 => DefaultView::Cards,
                4 => DefaultView::List,
                2 => DefaultView::Columns,
                _ => DefaultView::Details,
            };
            // (the keys added later - tag, path, sync - belong to one folder's layout; the settings file
            // keeps only the keys every build reads, so the default stays as it was)
            if !l.sort.is_extra() {
                s.default_sort = l.sort;
                s.default_sort_desc = l.desc;
                // the whole ordered list of columns, not only the first (issue 3226); a single
                // column layout clears any extra columns an earlier default held
                s.default_sort_then = l.then.to_list();
            }
            s.folders_first = l.dirs_first;
            s.files_first = l.files_first;
            s.default_group = group;
        });
    }

    /// Settings › the default row or icon size changed: a folder shown with the defaults (no layout of its own) takes the new size
    /// now, not only when it is opened again (issue 878: "no visible effect").
    ///
    /// WITH THE LAYOUTS SHARED ("the same layout in all folders") there is one layout, so the default size IS its size: every tab takes
    /// the size that changed and the shared layout keeps it. Until 1.0.10 the setting was never read in that mode (a new tab began
    /// with the built-in size or the shared layout's): one way it can "still not work" after the two earlier fixes.
    fn default_sizes_changed(&mut self, before: (u8, u8), now: (u8, u8), cx: &mut Context<Self>) {
        let (row, grid) = (now.0.min(ROW_SIZES.len() as u8 - 1), now.1.min(GRID_SIZES.len() as u8 - 1));
        if cx.global::<crate::settings::Settings>().sync_layout {
            // (only the size that was changed: the other may have been chosen in the tab)
            if before.0 != now.0 {
                self.row_size = row;
            }
            if before.1 != now.1 {
                self.grid_size = grid;
            }
            let key = std::path::Path::new(SHARED_LAYOUT);
            let mut shared = crate::layouts::get(key, cx).unwrap_or_else(|| self.layout_now());
            let sizes = shared_sizes_after((shared.row_size, shared.grid_size), before, (row, grid));
            if sizes != (shared.row_size, shared.grid_size) {
                (shared.row_size, shared.grid_size) = sizes;
                crate::layouts::set(key, shared, cx);
            }
            return;
        }
        let Some(p) = own_layout_key(self.location()) else { return };
        if crate::layouts::get(&p, cx).is_some() {
            return;
        }
        self.row_size = row;
        self.grid_size = grid;
    }

    /// Settings › Folders first was flipped: this folder takes the new order now and every
    /// remembered layout takes it too (issue 2949). Unlike the default sizes above the switch
    /// is not only for folders without a layout of their own: a remembered layout holds the
    /// order as it stood when the folder was last touched, so the switch reached no folder the
    /// user had ever shown and a restart read the old order back. The order chosen in one
    /// folder from its Sort menu stands from then on, until the switch moves again.
    fn folder_order_changed(&mut self, order: (bool, bool), cx: &mut Context<Self>) {
        crate::layouts::set_order_everywhere(order.0, order.1, cx);
        let spec = SortSpec { dirs_first: order.0, files_first: order.1, ..self.sort };
        if spec == self.sort {
            return;
        }
        // a list sorted by a property column follows the folder order, as from the Sort menu
        if self.props_sort_spec_changed(spec, cx) {
            return;
        }
        self.sort = spec;
        self.sortx_ensure(cx);
        if !self.sortx_must_wait() {
            self.rebuild_after_sort(cx);
        }
    }

    /// Per-folder memory: the user changed the view, sort or grouping of this folder.
    fn remember_layout(&mut self, cx: &mut Context<Self>) {
        self.adaptive_pending = false;
        self.pending_layout_properties = None;
        // "the same layout in all folders": one layout, kept for every new tab and the next start (Threads report: the size went back
        // to the second step after a restart; nothing was saved at all)
        if cx.global::<crate::settings::Settings>().sync_layout {
            let l = self.layout_now();
            crate::layouts::set(std::path::Path::new(SHARED_LAYOUT), l, cx);
            return;
        }
        match self.location().clone() {
            Location::Path(p) => {
                let l = self.layout_now();
                crate::layouts::set(&p, l, cx);
            }
            // each shell folder (a phone's DCIM, Camera…) keeps its own sort and layout too (issue 1084)
            Location::Shell { parsing, .. } if !parsing.is_empty() => {
                let l = self.layout_now();
                crate::layouts::set(std::path::Path::new(&parsing), l, cx);
            }
            // every search shares one (issue 165: "Would be nice if it remembered the last time I searched I asked for the results to
            // be sorted by date")
            Location::Search { .. } => {
                let l = self.layout_now();
                crate::layouts::set(std::path::Path::new(SEARCH_LAYOUT), l, cx);
            }
            // each tag its own, as a folder (issue 254)
            Location::Tag(id) => {
                let l = self.layout_now();
                crate::layouts::set(&tag_layout_key(id), l, cx);
            }
            _ => {}
        }
    }

    /// On entering a folder: its remembered layout, else the defaults from Settings (and the
    /// adaptive choice once the listing is in). With "sync layout" on the tab keeps its own.
    fn apply_folder_layout(&mut self, cx: &mut Context<Self>) {
        let was_columns = self.view_mode == ViewMode::Columns;
        self.apply_folder_layout_inner(cx);
        // Columns is a way of walking the tree, not a look of one folder: it stays on from folder to folder (issue 51: going up to
        // a shallow folder switched back to the details layout, the folder's own remembered one, and the arrow keys stopped walking).
        // Another layout chosen from the menu leaves it, and the remembered layouts are used again from there. Only while walking:
        // a jump elsewhere (another drive, a place in the sidebar) gets that folder's own layout, else a folder's chosen layout was
        // lost on the way back (issue 254).
        let here = own_layout_key(self.location());
        let walking = columns_walk_continues(self.layout_dir.as_deref(), here.as_deref());
        self.layout_dir = here;
        if was_columns && walking {
            self.view_mode = ViewMode::Columns;
            self.adaptive_pending = false;
        }
    }

    fn apply_folder_layout_inner(&mut self, cx: &mut Context<Self>) {
        self.pending_layout_properties = None;
        // the folder's own Details columns, when it keeps its own layout (issues 755, 1084)
        self.own_cols = (!cx.global::<crate::settings::Settings>().sync_layout)
            .then(|| own_layout_key(self.location()))
            .flatten()
            .and_then(|p| crate::layouts::columns(&p, cx))
            .map(|mut c| {
                c.follow_settings(&cx.global::<crate::settings::Settings>().columns);
                c
            });
        let s = cx.global::<crate::settings::Settings>().clone();
        let first = !std::mem::replace(&mut self.layout_seeded, true);
        if s.sync_layout {
            // the tab keeps its own from folder to folder; a new tab (and every tab at a start) begins with the shared one
            if first {
                match crate::layouts::get(std::path::Path::new(SHARED_LAYOUT), cx) {
                    Some(l) => self.apply_layout_values(l, false, cx),
                    // nothing shared yet: the default sizes of Settings, as without sharing (issue 878)
                    None => {
                        self.row_size = s.default_row_size.min(ROW_SIZES.len() as u8 - 1);
                        self.grid_size = s.default_grid_size.min(GRID_SIZES.len() as u8 - 1);
                    }
                }
            } else {
                self.pending_layout_properties = Some((self.props.stored_sort().map(|(name, _)| name), self.props.stored_group()));
            }
            return;
        }
        // search results: as the last search was sorted and laid out (else as the folder searched in, the tab's)
        if matches!(self.location(), Location::Search { .. }) {
            if let Some(l) = crate::layouts::get(std::path::Path::new(SEARCH_LAYOUT), cx) {
                self.apply_layout_values(l, false, cx);
            }
            return;
        }
        if let Location::Tag(id) = self.location() {
            if let Some(l) = crate::layouts::get(&tag_layout_key(*id), cx) {
                self.apply_layout_values(l, false, cx);
            }
            return;
        }
        let Some(p) = own_layout_key(self.location()) else { return };
        let (l, adaptive) = folder_layout_for(&p, &s, cx);
        self.apply_layout_values(l, adaptive, cx);
    }

    /// The order a side column of the Columns view is listed in: the one its folder gets when it is opened (its own remembered
    /// layout, or the adaptive one), or the tab's when one layout is used for every folder.
    fn column_sort(&self, dir: &Path, cx: &mut App) -> SortSpec {
        let s = cx.global::<crate::settings::Settings>().clone();
        if s.sync_layout {
            return self.sort;
        }
        let (l, _) = folder_layout_for(dir, &s, cx);
        SortSpec { key: l.sort, dir: if l.desc { SortDir::Desc } else { SortDir::Asc }, dirs_first: l.dirs_first, files_first: l.files_first }
    }

    fn apply_layout_values(&mut self, l: crate::layouts::FolderLayout, adaptive: bool, cx: &mut Context<Self>) {
        self.pending_layout_properties = Some((l.sort_property, l.group_property));
        self.view_mode = match l.view {
            1 | 3 | 4 | 5 => ViewMode::Grid,
            2 => ViewMode::Columns,
            _ => ViewMode::Details,
        };
        self.grid_style = match l.view {
            3 => GridStyle::Cards,
            4 => GridStyle::List,
            5 => GridStyle::Photos,
            _ => GridStyle::Tiles,
        };
        self.sort = SortSpec { key: l.sort, dir: if l.desc { SortDir::Desc } else { SortDir::Asc }, dirs_first: l.dirs_first, files_first: l.files_first };
        // (a sort by tag or path has no further keys: its order is made from ranks)
        self.sort_then = if l.sort.needs_ranks() { SortThen::NONE } else { l.then };
        self.sorted_cache = None;
        self.row_size = l.row_size.min(ROW_SIZES.len() as u8 - 1);
        self.grid_size = l.grid_size.min(GRID_SIZES.len() as u8 - 1);
        self.group = GroupBy::from_index(l.group);
        self.photo_group = false;
        self.photo_group_off = l.photo_group_off;
        self.collapsed.clear();
        if self.group == GroupBy::Tag {
            self.refresh_tag_snap(cx);
        }
        self.adaptive_pending = adaptive;
    }

    fn restore_layout_properties(&mut self, cx: &mut Context<Self>) {
        let Some((sort, group)) = self.pending_layout_properties.take() else { return };
        if let Some(name) = sort {
            self.props_sort_by(Arc::from(name), cx);
        }
        if let Some(name) = group {
            self.props_group_by(Arc::from(name), cx);
        }
    }

}

/// Known folders with a layout of their own in adaptive mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KnownKind {
    Pictures,
    Downloads,
}

/// Pictures and Videos (and folders inside them), or Downloads itself.
/// The layout a folder opens with when every folder keeps its own: the one remembered for it, the adaptive one (Pictures and
/// Videos as a grid, Downloads newest first in date groups), else the defaults of Settings. True: adaptive, decided once listed.
fn folder_layout_for(p: &Path, s: &crate::settings::Settings, cx: &mut App) -> (crate::layouts::FolderLayout, bool) {
    match crate::layouts::get(p, cx) {
            Some(l) => (l, false),
            // Adaptive, like Explorer's folder types: Pictures and Videos as a grid, Downloads
            // newest first in date groups (the rest is decided once the folder is listed)
            None if s.default_view == crate::settings::DefaultView::Adaptive && known_kind(p).is_some() => {
                let grid = known_kind(p) != Some(KnownKind::Downloads);
                (
                    crate::layouts::FolderLayout {
                        view: if grid { 1 } else { 0 },
                        sort: if grid { s.default_sort } else { rf_core::SortKey::Modified },
                        desc: if grid { s.default_sort_desc } else { true },
                        dirs_first: s.folders_first,
                        files_first: !s.folders_first && s.files_first,
                        row_size: s.default_row_size.min(ROW_SIZES.len() as u8 - 1),
                        grid_size: s.default_grid_size.min(GRID_SIZES.len() as u8 - 1),
                        group: if grid { crate::settings_view::group_ix(&s.default_group) as u8 } else { 3 },
                        then: if grid { SortThen::from_list(s.default_sort, &s.default_sort_then) } else { SortThen::NONE },
                        sort_property: None,
                        group_property: None,
                        photo_group_off: false,
                    },
                    false,
                )
            }
            None => (
                crate::layouts::FolderLayout {
                    view: match s.default_view {
                        crate::settings::DefaultView::Grid => 1,
                        crate::settings::DefaultView::Columns => 2,
                        crate::settings::DefaultView::List => 4,
                        crate::settings::DefaultView::Cards => 3,
                        _ => 0,
                    },
                    sort: s.default_sort,
                    desc: s.default_sort_desc,
                    dirs_first: s.folders_first,
                    files_first: !s.folders_first && s.files_first,
                    row_size: s.default_row_size.min(ROW_SIZES.len() as u8 - 1),
                    grid_size: s.default_grid_size.min(GRID_SIZES.len() as u8 - 1),
                    group: crate::settings_view::group_ix(&s.default_group) as u8,
                    then: SortThen::from_list(s.default_sort, &s.default_sort_then),
                    sort_property: None,
                    group_property: None,
                    photo_group_off: false,
                },
                s.default_view == crate::settings::DefaultView::Adaptive,
            ),
        }
}

fn known_kind(p: &std::path::Path) -> Option<KnownKind> {
    use rf_win::known::KnownFolder;
    static PATHS: std::sync::OnceLock<Vec<(std::path::PathBuf, KnownKind)>> = std::sync::OnceLock::new();
    let paths = PATHS.get_or_init(|| {
        [(KnownFolder::Pictures, KnownKind::Pictures), (KnownFolder::Videos, KnownKind::Pictures), (KnownFolder::Downloads, KnownKind::Downloads)]
            .into_iter()
            .filter_map(|(k, kind)| k.path().map(|p| (p, kind)))
            .collect()
    });
    let lower = |q: &std::path::Path| q.to_string_lossy().to_lowercase();
    let here = lower(p);
    paths.iter().find_map(|(root, kind)| {
        let r = lower(root);
        match kind {
            KnownKind::Downloads => (here == r).then_some(*kind),
            KnownKind::Pictures => (here == r || here.starts_with(&format!("{r}\\"))).then_some(*kind),
        }
    })
}

impl FolderView {
    /// Adaptive layout: a folder of mostly pictures and videos opens as a grid.
    fn apply_adaptive(&mut self) {
        if !self.adaptive_pending {
            return;
        }
        self.adaptive_pending = false;
        let files: Vec<&Entry> = self.entries.iter().filter(|e| !e.is_dir()).collect();
        let media = files
            .iter()
            .filter(|e| matches!(icons::category(e), icons::Category::Image | icons::Category::Video))
            .count();
        if files.len() >= 4 && media * 2 >= files.len() {
            self.view_mode = ViewMode::Grid;
            self.grid_style = GridStyle::Tiles;
        }
    }

    fn grouped(&self) -> bool {
        self.view_mode == ViewMode::Details && !self.rows.is_empty()
    }

    /// An item's Git state, when its folder is in a repository (for the hover card: the letter beside a name says little alone).
    fn git_state_of(&self, ei: u32) -> Option<rf_win::git::FileState> {
        let git = self.git.as_ref()?;
        let e = self.entries.get(ei as usize)?;
        rf_win::git::state_for_child(git, self.parent_of(ei)?, &e.name)
    }

    /// The Grid with group headers (`GridUnit`).
    fn grid_grouped(&self) -> bool {
        self.view_mode == ViewMode::Grid && !self.rows.is_empty()
    }

    /// The Photos layout is on (`photos.rs`).
    fn photos(&self) -> bool {
        self.view_mode == ViewMode::Grid && self.grid_style == GridStyle::Photos
    }

    /// The row height Photos aims for, from the Size slider: 1.4 times the Grid's tile width at that size (124 px tiles: 174 px rows).
    fn photo_target_h(&self) -> f32 {
        (GRID_SIZES[self.grid_size as usize].0 * 1.4).round()
    }

    /// The Photos layout for the width the list has now, made again when what it comes from changed (the listing, the width, the size,
    /// or a picture whose shape became known).
    fn photo_layout_now(&mut self) -> std::rc::Rc<photos::Layout> {
        let width = (f32::from(self.content_width) - 12.).max(1.);
        let target = self.photo_target_h();
        let key: PhotoKey = (self.view_gen, width as i32, target as i32, self.photo_aspect_gen);
        if let Some((k, l)) = &self.photo_layout
            && *k == key
        {
            return l.clone();
        }
        let sections = photos::sections(&self.rows, self.visible.len());
        let (entries, visible, aspects) = (&self.entries, &self.visible, &self.photo_aspects);
        let is_pic = |vi: usize| {
            let e = &entries[visible[vi] as usize];
            !e.is_dir() && matches!(icons::category(e), icons::Category::Image | icons::Category::Video)
        };
        let aspect = |vi: usize| aspects.get(&entries[visible[vi] as usize].name).copied().unwrap_or(1.);
        let l = std::rc::Rc::new(photos::layout(&sections, self.visible.len(), is_pic, aspect, width.floor(), target));
        self.photo_layout = Some((key, l.clone()));
        l
    }

    /// A picture's shape became known (its thumbnail came): the layout is made again when it differs from the one it was made with.
    fn note_photo_aspect(&mut self, ei: u32, aspect: f32) {
        let name = self.entries[ei as usize].name.clone();
        if self.photo_aspects.get(&name).is_none_or(|a| (a / aspect - 1.).abs() > 0.01) {
            self.photo_aspects.insert(name, aspect);
            self.photo_aspect_gen += 1;
        }
    }

    /// Slices per row of tiles in the grouped Grid, and a slice's height (a group header's).
    fn grid_slices(&self) -> (usize, Pixels) {
        let rh = f32::from(self.grid_row_h());
        let m = (rh / 30.).round().max(2.) as usize;
        (m, px(rh / m as f32))
    }

    /// The grouped Grid's lines, made again when what they come from changed.
    fn grid_units_now(&mut self) -> std::rc::Rc<(Vec<GridUnit>, Vec<usize>)> {
        let key = (self.rows.len(), self.visible.len(), self.grid_cols.max(1), self.grid_slices().0);
        if key != self.grid_units_for || self.grid_units.0.is_empty() {
            self.grid_units = std::rc::Rc::new(grid_units(&self.rows, key.2, key.3));
            self.grid_units_for = key;
        }
        self.grid_units.clone()
    }

    /// The list line to scroll to for visible index `vi`: in the grouped Grid the first or the last slice of its row of tiles,
    /// whichever brings the whole row into view from where the list stands.
    fn grid_line_of(&mut self, vi: usize) -> usize {
        if self.photos() {
            let layout = self.photo_layout_now();
            let Some(line) = layout.line_of.get(vi).and_then(|&li| layout.lines.get(li)) else { return 0 };
            let top = (-f32::from(self.scroll.0.borrow().base_handle.offset().y) / photos::UNIT).max(0.) as usize;
            return if line.first < top { line.first } else { line.first + line.units - 1 };
        }
        if !self.grid_grouped() {
            return vi / self.grid_cols.max(1);
        }
        let units = self.grid_units_now();
        let first = units.1.get(vi).copied().unwrap_or(0);
        let (m, unit) = self.grid_slices();
        let top = (-f32::from(self.scroll.0.borrow().base_handle.offset().y) / f32::from(unit)).max(0.) as usize;
        if first < top { first } else { first + m - 1 }
    }

    /// Up or down one row of tiles in the grouped Grid: the same column of the next (previous) row, across a group header, or that
    /// row's last tile when it is shorter.
    fn grid_vertical(&mut self, vi: usize, down: bool) -> usize {
        let units = self.grid_units_now();
        let m = self.grid_slices().0;
        let Some(&first) = units.1.get(vi) else { return vi };
        let GridUnit::Tiles { start, .. } = units.0[first] else { return vi };
        let col = vi - start;
        let mut u = first as isize;
        loop {
            u += if down { m as isize } else { -1 };
            match usize::try_from(u).ok().and_then(|u| units.0.get(u)) {
                None => return vi,
                Some(GridUnit::Header(..)) => {
                    if down {
                        u -= m as isize - 1;
                    }
                }
                Some(GridUnit::Tiles { start, len, .. }) => return start + col.min(len - 1),
            }
        }
    }

    /// Details-list row for a visible index (accounts for group headers).
    /// The list line to scroll to for visible index `vi`: the grid's row of tiles in the Grid (a Back or Up there brought the folder
    /// one came out of to the line of its INDEX, four times further down with four tiles a row: Discord, 2026-11-29), else
    /// [`Self::list_row`].
    fn scroll_line(&mut self, vi: usize) -> usize {
        if self.view_mode == ViewMode::Grid { self.grid_line_of(vi) } else { self.list_row(vi) }
    }

    fn list_row(&self, vi: usize) -> usize {
        if self.grouped() { self.row_of_vi.get(vi).copied().unwrap_or(vi) } else { vi }
    }

    pub fn set_query(&mut self, q: String, cx: &mut Context<Self>) {
        // ("kind:video" is the list of that kind's extensions, here as in the search of the subfolders)
        let q = crate::search_kinds::expand(&q);
        if self.filter.query != q {
            self.filter.query = q;
            self.rebuild_visible();
            cx.notify();
        }
    }

    pub fn toggle_hidden(&mut self, cx: &mut Context<Self>) {
        let v = !self.filter.show_hidden;
        crate::settings::update(cx, |s| s.show_hidden = v);
    }

    pub fn set_sort_spec(&mut self, spec: SortSpec, cx: &mut Context<Self>) {
        // a list sorted by a property column follows a change of direction or folder order
        if self.props_sort_spec_changed(spec, cx) {
            // (the list keeps its order until the property sort has been made again)
            cx.notify();
            return;
        }
        self.props_drop_sort();
        self.sort = spec;
        // the menu's "Sort by" sets one key
        self.drop_sort_then();
        self.measure_all_for_size_sort(cx);
        // (a sort by tag or path keeps the list as it is until its ranks are made: sorted by name now
        // and by the ranks a moment later would be two sorts and a flicker)
        self.sortx_ensure(cx);
        if !self.sortx_must_wait() {
            self.rebuild_after_sort(cx);
        }
        self.remember_layout(cx);
        cx.notify();
    }

    /// By `key` in direction `dir`, whatever the list was sorted by (a sort by a property column ends too). Unlike a click on the
    /// column header it never flips: the same command again leaves the order as it is, so a shortcut always lands on it.
    pub fn sort_fixed(&mut self, key: SortKey, dir: SortDir, cx: &mut Context<Self>) {
        let spec = SortSpec { key, dir, ..self.sort };
        self.props_drop_sort();
        self.set_sort_spec(spec, cx);
    }

    /// Drops the keys after the first one (the sort goes back to one column). The sorted order cached
    /// for the old chain goes with it.
    fn drop_sort_then(&mut self) {
        if !self.sort_then.is_empty() {
            self.sort_then = SortThen::NONE;
            self.sorted_cache = None;
        }
    }

    /// A plain click on a column header: that column alone (the second click on it flips it).
    pub fn set_sort(&mut self, key: SortKey, cx: &mut Context<Self>) {
        // from a sort by a property column, a fixed column starts as a new sort (not a flip of the one under it)
        self.sort = if self.props.sort_active() { self.props_fixed_sort(key) } else { self.sort.toggled(key) };
        self.drop_sort_then();
        self.props_drop_sort();
        self.measure_all_for_size_sort(cx);
        self.sortx_ensure(cx);
        if !self.sortx_must_wait() {
            self.rebuild_after_sort(cx);
        }
        self.remember_layout(cx);
        cx.notify();
    }

    /// Shift+click on a column header: sorts by several columns. A column not sorting yet becomes the next key, one that sorts
    /// flips its direction (see `SortSpec::shift_toggled`). From a sort by a property column, by tag or by path there is no key to
    /// add to, so it is a plain click.
    pub fn set_sort_added(&mut self, key: SortKey, cx: &mut Context<Self>) {
        if self.props.sort_active() || self.sort.key.needs_ranks() || key.needs_ranks() {
            return self.set_sort(key, cx);
        }
        (self.sort, self.sort_then) = self.sort.shift_toggled(self.sort_then, key);
        self.sorted_cache = None;
        self.measure_all_for_size_sort(cx);
        self.rebuild_after_sort(cx);
        self.remember_layout(cx);
        cx.notify();
    }

    // ---------- selection ----------

    /// Tab / Shift+Tab while an item is being renamed (the window's pane-walking keys come here then): the name is applied and the
    /// next (previous) item's name is edited, as in Explorer (issue 395). The list goes round: Tab on the last item comes to the
    /// first, Shift+Tab on the first to the last, as Windows Explorer's rename box does. With a single item there is nowhere to go and
    /// the name is just applied. Not on while a question or a notice about the name is showing. False when nothing is being renamed.
    pub(crate) fn rename_step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ei) = self.renaming.as_ref().map(|(i, _)| *i) else { return false };
        let Some(vi) = self.visible.iter().position(|&i| i == ei) else { return false };
        let len = self.visible.len();
        let next = (len > 1).then(|| if forward { (vi + 1) % len } else { (vi + len - 1) % len });
        let next_ei = next.map(|n| self.visible[n]);
        let quiet = self.commit_rename_quietly(window, cx);
        let Some(next_ei) = next_ei.filter(|_| quiet) else { return true };
        // (the item just renamed is not selected again when the watcher brings its new name: the box has moved on)
        self.clear_reselect();
        if let Some(nvi) = self.visible.iter().position(|&i| i == next_ei) {
            self.select_only(nvi);
            let line = self.scroll_line(nvi);
            self.scroll.scroll_to_item(line, ScrollStrategy::Nearest);
            self.begin_rename(window, cx);
        }
        true
    }

    fn select_only(&mut self, vi: usize) {
        self.selected.clear();
        self.focus_walk = false;
        if let Some(&ei) = self.visible.get(vi) {
            self.selected.insert(ei);
            self.cursor = Some(vi);
            self.anchor = Some(vi);
        }
    }

    fn select_range(&mut self, from: usize, to: usize) {
        self.focus_walk = false;
        self.cursor = Some(select_between(&mut self.selected, &self.visible, from, to));
    }

    /// The keyboard came to the list with Tab (issue 38): the item it is on (else the first selected) is brought into view; with
    /// nothing selected the first item is selected, so the move of the keyboard can be seen.
    pub(crate) fn keyboard_entered(&mut self, cx: &mut Context<Self>) {
        // the bin page keeps its own rows and selection (issue 4440): Tab lands there and not on this list
        if matches!(self.location(), Location::RecycleBin) {
            let rv = self.bin_view(cx);
            rv.update(cx, |r, cx| r.keyboard_entered(cx));
            return;
        }
        if self.visible.is_empty() || self.view_mode == ViewMode::Columns {
            return;
        }
        let vi = self.cursor.filter(|&c| c < self.visible.len()).or_else(|| self.visible.iter().position(|ei| self.selected.contains(ei)));
        let vi = match vi {
            Some(vi) => vi,
            None => {
                self.select_only(0);
                0
            }
        };
        self.cursor = Some(vi);
        self.focus_walk = false;
        self.reveal_item(vi);
        cx.notify();
    }

    /// The selection moves to the next or the previous item (DirectLook's arrow keys, see `workspace::step_quick_look`).
    pub(crate) fn step_selection(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.move_cursor(if forward { 1 } else { -1 }, false, cx);
    }

    /// Use the file list's row navigation while retaining focus in the filter input.
    pub(crate) fn step_filter_selection(&mut self, forward: bool, cx: &mut Context<Self>) -> bool {
        if self.visible.is_empty() || self.renaming.is_some() {
            return false;
        }
        // A filter change can leave the cursor at an index that now points to another item.
        if !self.cursor.and_then(|i| self.visible.get(i)).is_some_and(|ei| self.selected.contains(ei)) {
            self.cursor = self.visible.iter().position(|ei| self.selected.contains(ei));
        }
        self.move_cursor(if forward { self.row_step() } else { -self.row_step() }, false, cx);
        self.selected.len() == 1 && self.cursor_entry().is_some()
    }

    /// Enter after arrow navigation opens the chosen result; otherwise act like a single click on the first result.
    /// Returns true only when an open was requested, so the workspace can end the filter session.
    /// Never use a selection left over from before filtering.
    pub(crate) fn accept_filter_result(&mut self, arrow_used: bool, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() {
            return false;
        }
        let Some(action) = filter_enter_target(&self.visible, &self.selected, arrow_used, |ei| self.opens_on_single_click(ei, cx)) else {
            return false;
        };
        let opens = action.opens();
        match action {
            FilterEnter::OpenSelected(ei) => self.open_entry(ei, cx),
            FilterEnter::SelectFirst => {
                self.select_only(0);
                self.reveal_item(0);
                cx.notify();
            }
            FilterEnter::OpenFirst(ei) => {
                self.select_only(0);
                self.reveal_item(0);
                self.open_entry(ei, cx);
                cx.notify();
            }
        }
        opens
    }

    /// Where an extending move starts from (`Home`, `End`, or a Shift step): the item the keyboard is on, else the last one the
    /// anchor held (the selection was cleared with Escape), else the first item for a move down or the last for a move up.
    fn extend_anchor(&self, delta: isize, last: usize) -> usize {
        self.anchor.or(self.cursor).unwrap_or(if delta >= 0 { 0 } else { last })
    }

    /// The visible index a move of `delta` lands on (the grouped Grid's vertical step included).
    fn next_index(&mut self, delta: isize) -> Option<usize> {
        let last = self.visible.len().checked_sub(1)? as isize;
        Some(match self.cursor {
            None => {
                // (Home / End come as extreme deltas: with nothing focused yet they still go to the first / last item)
                if delta == isize::MIN / 2 {
                    0
                } else if delta == isize::MAX / 2 {
                    last
                } else if delta >= 0 {
                    0
                } else {
                    last
                }
            }
            // Photos: a step down or up goes to the picture under or over, the others by the order the items are drawn in
            Some(c) if self.photos() && self.photo_layout.is_some() => {
                let layout = &self.photo_layout.as_ref()?.1;
                match layout.pos_of.get(c).copied().filter(|&p| p != usize::MAX) {
                    None => c as isize,
                    Some(_) if delta.unsigned_abs() == PHOTO_ROW_STEP as usize => layout.vertical(c, delta > 0) as isize,
                    Some(pos) => layout.order[(pos as isize + delta).clamp(0, layout.order.len() as isize - 1) as usize] as isize,
                }
            }
            // (in the grouped Grid a step of a row's width is a step to the row below or above, across group headers)
            Some(c) if self.grid_grouped() && self.grid_cols > 1 && delta.unsigned_abs() == self.grid_cols => self.grid_vertical(c, delta > 0) as isize,
            Some(c) => (c as isize + delta).clamp(0, last),
        } as usize)
    }

    fn move_cursor(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        // (the arrow keys are the rename box's while it is open: they moved the selection behind it, issue 464)
        if self.visible.is_empty() || self.renaming.is_some() {
            return;
        }
        let Some(next) = self.next_index(delta) else { return };
        let last = self.visible.len() - 1;
        if extend {
            let anchor = self.extend_anchor(delta, last);
            self.anchor = Some(anchor);
            self.select_range(anchor, next);
        } else {
            self.select_only(next);
        }
        self.reveal_item(next);
        cx.notify();
    }

    /// A move of the keyboard by an arrow, Page or Home / End key. In Total Commander's keys (Settings → `tc_keys`) it moves the
    /// cursor only and the marks stay (they are what Insert, Space and * made), unless Settings → `tc_arrows_unmark` takes them off;
    /// otherwise the selection follows the keyboard. `ctrl`: held with the key, the Explorer walk that leaves the selection alone.
    fn key_move_with(&mut self, delta: isize, ctrl: bool, cx: &mut Context<Self>) {
        match move_selection(ctrl, self.tc_on && self.view_mode != ViewMode::Columns, self.tc_unmark) {
            MoveSelection::Follow => self.move_cursor(delta, false, cx),
            MoveSelection::Keep => self.move_focus(delta, cx),
            MoveSelection::Clear => {
                // (only when the cursor can move: in an empty list or under a rename the marks stay)
                if !self.visible.is_empty() && self.renaming.is_none() {
                    self.selected.clear();
                }
                self.move_focus(delta, cx);
            }
        }
    }

    fn key_move(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.key_move_with(delta, false, cx)
    }

    /// Space in Total Commander's keys: the item under the cursor is marked, or unmarked, and the cursor stays (a list just opened:
    /// the first item). False when the key is not ours: a name being typed ahead, a rename, an empty list.
    pub(crate) fn tc_space(&mut self, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() || self.visible.is_empty() {
            return false;
        }
        if !self.typeahead.0.is_empty() && self.typeahead.1.elapsed() <= std::time::Duration::from_millis(900) {
            return false;
        }
        let Some(vi) = space_target(self.cursor, self.visible.len()) else { return false };
        toggle_mark(&mut self.selected, self.visible[vi]);
        self.cursor = Some(vi);
        self.anchor = Some(vi);
        self.focus_walk = true;
        self.reveal_item(vi);
        cx.notify();
        true
    }

    /// * in Total Commander's keys: every item marked when one is not, else every mark taken off. The cursor stays where it is.
    pub(crate) fn tc_mark_all(&mut self, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() || self.visible.is_empty() {
            return false;
        }
        toggle_all(&self.visible, &mut self.selected);
        self.focus_walk = true;
        cx.notify();
        true
    }

    /// F3 in Total Commander's keys: the preview (Space's in the upstream keys) of the item under the cursor.
    pub(crate) fn tc_preview(&mut self, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() {
            return false;
        }
        if self.preview_target().is_some() || QUICK_LOOK_OPEN.load(Ordering::Relaxed) {
            cx.emit(FolderEvent::QuickLook);
            return true;
        }
        false
    }

    /// Items a command acts on: the marked ones, else (Total Commander's keys) the one under the cursor. Entry numbers, in order.
    fn acted_on(&self) -> Vec<u32> {
        let under_cursor = self.cursor.and_then(|c| self.visible.get(c)).copied();
        acted_on_of(&self.selected, self.tc_on, under_cursor, &self.visible)
    }

    /// Moves the keyboard focus (the outline) without touching the selection: the Explorer walk with Ctrl+arrows, whose
    /// items are then marked or unmarked with Ctrl+Space.
    fn move_focus(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.visible.is_empty() || self.renaming.is_some() {
            return;
        }
        let Some(next) = self.next_index(delta) else { return };
        self.cursor = Some(next);
        self.focus_walk = true;
        self.reveal_item(next);
        cx.notify();
    }

    /// Insert in Total Commander's keys (Settings → `tc_keys`): the item under the keyboard cursor is marked, or unmarked, and the
    /// others stay as they are; then the cursor goes to the next item ([`insert_step`]).
    pub(crate) fn mark_and_step(&mut self, cx: &mut Context<Self>) {
        if self.renaming.is_some() {
            return;
        }
        let Some((mark, next)) = insert_step(self.cursor, self.visible.len()) else { return };
        if let Some(&ei) = mark.and_then(|vi| self.visible.get(vi)) {
            toggle_mark(&mut self.selected, ei);
        }
        self.cursor = Some(next);
        self.anchor = Some(next);
        // (the outline shows where the keyboard is, on a marked item or not, as after Ctrl+arrows)
        self.focus_walk = true;
        self.reveal_item(next);
        cx.notify();
    }

    fn grid_tile_w(&self) -> Pixels {
        match self.grid_style {
            GridStyle::Tiles => px(GRID_SIZES[self.grid_size as usize].0),
            GridStyle::Cards => px(300.),
            GridStyle::List => px(self.list_tile_w),
            // (what is not a picture is drawn as the Grid's smallest tile)
            GridStyle::Photos => px(photos::OTHER_W),
        }
    }
    fn grid_row_h(&self) -> Pixels {
        match self.grid_style {
            GridStyle::Photos => px(photos::OTHER_PITCH),
            // (the size line under the name, when it is on, is one more line of the name's height: issue 841)
            GridStyle::Tiles => px(tile_row_h(
                GRID_SIZES[self.grid_size as usize].1 - if crate::settings::compact_items() { COMPACT_TILE_SAVE } else { 0. },
                extra_name_lines() + usize::from(crate::settings::tile_size_line()),
                self.name_line,
            )),
            GridStyle::Cards => px(CARD_ROW_H),
            // (Settings › Compact spacing: lower lines, as Details' rows are; it did not touch the List, a Discord report)
            GridStyle::List => px(if crate::settings::compact_items() { LIST_ROW_COMPACT } else { LIST_ROW }),
        }
    }
    fn grid_thumb_px(&self) -> u32 {
        match self.grid_style {
            GridStyle::Tiles => GRID_SIZES[self.grid_size as usize].2,
            GridStyle::Cards => 96,
            GridStyle::List => 32,
            // (a picture's own thumbnail is asked for at its row's size, `photo_cell`; this is for the tiles of the others)
            GridStyle::Photos => GRID_SIZES[0].2,
        }
    }

    /// The details list's empty strip on its right, for this list's width (see [`details_gutter`]).
    pub(crate) fn gutter(&self) -> f32 {
        details_gutter(f32::from(self.content_width))
    }

    pub fn row_h(&self) -> Pixels {
        let sizes = if crate::settings::compact_items() {
            &COMPACT_ROW_SIZES
        } else if crate::settings::explorer_metrics() {
            &EXPLORER_ROW_SIZES
        } else {
            &ROW_SIZES
        };
        px(sizes[(self.row_size as usize).min(sizes.len() - 1)])
    }

    /// How many stops the layout panel's size slider shows for the layout on screen: one per size it has
    /// (Details' row heights, the Tiles grid's steps). Layouts without sizes keep the slider's old five.
    pub(crate) fn size_stops(mode: ViewMode, style: GridStyle) -> usize {
        match (mode, style) {
            (ViewMode::Details, _) => ROW_SIZES.len(),
            (ViewMode::Grid, GridStyle::Tiles | GridStyle::Photos) => GRID_SIZES.len(),
            _ => 5,
        }
    }

    /// The "Size" slider's position for the current layout (`None`: it has no sizes).
    pub fn layout_size(&self) -> Option<u8> {
        match (self.view_mode, self.grid_style) {
            (ViewMode::Details, _) => Some(self.row_size),
            (ViewMode::Grid, GridStyle::Tiles | GridStyle::Photos) => Some(self.grid_size),
            // (the List filled column by column sizes each column by its names already: no slider there)
            (ViewMode::Grid, GridStyle::List) if self.list_rows == 0 => Some(self.list_size),
            _ => None,
        }
    }

    /// The layouts Ctrl+wheel steps through with Settings › "Ctrl+wheel changes the layout" (issue 333), in this order.
    /// (Photos sits after the grid's tiles: it was missing, so Ctrl+wheel never reached it, issue 1710.)
    const WHEEL_LAYOUTS: [(ViewMode, GridStyle); 6] = [
        (ViewMode::Details, GridStyle::Tiles),
        (ViewMode::Grid, GridStyle::List),
        (ViewMode::Grid, GridStyle::Cards),
        (ViewMode::Grid, GridStyle::Tiles),
        (ViewMode::Grid, GridStyle::Photos),
        (ViewMode::Columns, GridStyle::Tiles),
    ];

    /// The next (`delta` > 0) or the previous layout of [`Self::WHEEL_LAYOUTS`]; it stops at both ends.
    fn step_layout(&mut self, delta: i32, cx: &mut Context<Self>) {
        let now = match self.view_mode {
            ViewMode::Details => 0,
            ViewMode::Columns => Self::WHEEL_LAYOUTS.len() - 1,
            ViewMode::Grid => Self::WHEEL_LAYOUTS.iter().position(|(m, s)| *m == ViewMode::Grid && *s == self.grid_style).unwrap_or(3),
        };
        let next = (now as i32 + delta).clamp(0, Self::WHEEL_LAYOUTS.len() as i32 - 1) as usize;
        if next != now {
            let (mode, style) = Self::WHEEL_LAYOUTS[next];
            self.set_layout(mode, style, cx);
        }
    }

    /// One size of the layout shown bigger (`delta` > 0) or smaller, where it has sizes.
    fn step_size(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(now) = self.layout_size() else { return };
        let max = match (self.view_mode, self.grid_style) {
            (ViewMode::Details, _) => ROW_SIZES.len(),
            (_, GridStyle::List) => LIST_WIDTHS.len() + 1,
            _ => GRID_SIZES.len(),
        } as i32 - 1;
        let next = (now as i32 + delta).clamp(0, max) as u8;
        if next != now {
            self.set_layout_size(next, cx);
        }
    }

    pub fn set_layout_size(&mut self, n: u8, cx: &mut Context<Self>) {
        match (self.view_mode, self.grid_style) {
            (ViewMode::Details, _) => self.row_size = n.min(ROW_SIZES.len() as u8 - 1),
            (ViewMode::Grid, GridStyle::Tiles | GridStyle::Photos) => self.grid_size = n.min(GRID_SIZES.len() as u8 - 1),
            (ViewMode::Grid, GridStyle::List) => {
                // (one width for every folder, as the List had: kept in Settings, not with the folder's layout)
                let n = n.min(LIST_WIDTHS.len() as u8);
                self.list_size = n;
                crate::settings::update(cx, |s| s.list_item_width = n);
                cx.notify();
                return;
            }
            _ => return,
        }
        self.remember_layout(cx);
        cx.notify();
    }

    /// One size step bigger (`delta` > 0) or smaller, as Explorer's Ctrl+wheel goes: Details, List, then the grid from its smallest
    /// size up, and back down the same way. (The List step was missing until 1.0.7: from the smallest grid it went straight to
    /// Details.)
    pub fn zoom(&mut self, delta: i32, cx: &mut Context<Self>) {
        let list = self.view_mode == ViewMode::Grid && self.grid_style == GridStyle::List;
        if self.photos() {
            // (Photos has the sizes of the Grid's tiles and stays Photos while they change)
            let n = (self.grid_size as i32 + delta).clamp(0, GRID_SIZES.len() as i32 - 1) as u8;
            if n != self.grid_size {
                self.grid_size = n;
                self.remember_layout(cx);
                cx.notify();
            }
            return;
        }
        if self.view_mode != ViewMode::Grid || self.grid_style != GridStyle::Tiles {
            if delta > 0 {
                if self.view_mode == ViewMode::Details {
                    self.set_layout(ViewMode::Grid, GridStyle::List, cx);
                } else {
                    self.grid_size = 0;
                    self.set_view_mode(ViewMode::Grid, cx);
                }
            } else if list {
                self.set_view_mode(ViewMode::Details, cx);
            }
            return;
        }
        if delta < 0 && self.grid_size == 0 {
            self.set_layout(ViewMode::Grid, GridStyle::List, cx);
            return;
        }
        let n = (self.grid_size as i32 + delta).clamp(0, GRID_SIZES.len() as i32 - 1) as u8;
        if n != self.grid_size {
            self.grid_size = n;
            self.remember_layout(cx);
            cx.notify();
        }
    }

    fn row_step(&self) -> isize {
        if self.photos() {
            // (rows of pictures hold any number of them: a step down is told from a step of items by this size, see `next_index`)
            PHOTO_ROW_STEP
        } else if self.view_mode == ViewMode::Grid && self.list_rows == 0 {
            self.grid_cols.max(1) as isize
        } else {
            1
        }
    }

    /// A step sideways: an item in the grid, a column of the List filled column by column.
    fn side_step(&self) -> isize {
        if self.list_rows > 0 { self.list_rows as isize } else { 1 }
    }

    /// Whether the folder shows the List layout filled column by column (Settings: `list_columns_first`; issue 170: "an optional
    /// Explorer-style List view that fills each column from top to bottom before starting the next column to the right").
    fn column_list(&self, cx: &App) -> bool {
        self.view_mode == ViewMode::Grid
            && self.grid_style == GridStyle::List
            && !self.grid_grouped()
            && cx.global::<crate::settings::Settings>().list_columns_first
    }

    /// The List filled column by column, as Explorer's List is: each column as many rows as the view is tall, the columns side by
    /// side and scrolled sideways (the wheel too). Only the columns in view are built. `before`: the rows per column of the last
    /// frame (the view's height is known from the frame before: a change draws once more).
    fn render_column_list(&mut self, before: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let count = self.visible.len();
        let base = self.scroll.0.borrow().base_handle.clone();
        let view = base.bounds();
        let row_h = self.grid_row_h();
        let view_h = if view.size.height > px(1.) { f32::from(view.size.height) } else { 480. };
        let rows = (((view_h - LIST_PAD_TOP * 2.) / f32::from(row_h)).floor() as usize).max(1);
        self.list_rows = rows;
        self.grid_cols = 1;
        if rows != before || view.size.height <= px(1.) {
            window.request_animation_frame();
        }
        let ext = ExtDisplay::from_settings(cx.global::<crate::settings::Settings>());
        // the name being typed while an item is renamed: its column follows it (issue 4639)
        let renaming = self.renaming.as_ref().map(|(ei, inp)| (*ei, crate::rtl::strip_edit_marks(&inp.value(cx))));
        let widths = self.list_column_widths(rows, ext, list_chrome(cx), renaming, window);
        let mut x = LIST_PAD_LEFT;
        self.list_cols = widths
            .iter()
            .map(|&w| {
                let c = (x, w);
                x += w + f32::from(GRID_GAP);
                c
            })
            .collect();
        // the item a Back came back to, now that the columns are this folder's (`list_reveal`)
        if let Some(name) = self.list_reveal.take()
            && let Some(vi) = self.visible.iter().position(|&i| *self.entries[i as usize].name == *name)
        {
            self.reveal_list_column(vi);
        }
        let total = x + LIST_PAD_LEFT;
        let off = -f32::from(base.offset().x);
        let width = if view.size.width > px(1.) { f32::from(view.size.width) } else { f32::from(self.content_width) };
        let first = self.list_cols.partition_point(|&(x, w)| x + w < off);
        let last = self.list_cols.partition_point(|&(x, _)| x <= off + width);
        let mut g = GridCellCtx {
            hover_select: cx.global::<crate::settings::Settings>().select_on_hover,
            p: Palette::for_window(window),
            tile_w: px(LIST_COL_MIN),
            row_h,
            thumb_px: picture_px(self.grid_thumb_px(), px(20.), window.scale_factor()),
            style: GridStyle::List,
            visual_px: px(20.),
            ext,
            renamed: self.renamed.clone(),
            hover: Palette::for_window(window).hover,
            compare_marks: self.compare_marks(cx),
            heat_now: cx.global::<crate::settings::Settings>().heatmap.then(now_ms),
            a11y: window.is_a11y_active(),
        };
        // Settings → "Alternating row colors": every other line across all the columns, under them, from the left padding to the
        // last column's end or the view's right edge
        let alternating = cx.global::<crate::settings::Settings>().alternating_rows;
        let stripe_w = px(total.max(width) - 2. * LIST_PAD_LEFT);
        let stripes: Vec<Div> = (1..rows.min(count))
            .step_by(2)
            .filter(|_| alternating)
            .map(|line| list_stripe(&g.p, row_h).top(px(LIST_PAD_TOP) + row_h * line as f32).left(px(LIST_PAD_LEFT)).w(stripe_w))
            .collect();
        let mut columns = Vec::with_capacity(last.saturating_sub(first));
        for c in first..last {
            let (cx0, cw) = self.list_cols[c];
            g.tile_w = px(cw);
            let mut col = v_flex().absolute().top(px(LIST_PAD_TOP)).left(px(cx0)).w(px(cw));
            for vi in c * rows..((c + 1) * rows).min(count) {
                g.hover = list_line(&g.p, alternating, (vi % rows) % 2 == 1).1;
                if let Some(cell) = self.grid_cell(vi, None, &g, window, cx) {
                    col = col.child(div().h(row_h).child(cell));
                }
            }
            columns.push(col);
        }
        div()
            .id("list-columns")
            .flex_1()
            .min_h_0()
            .overflow_x_scroll()
            .track_scroll(&base)
            // the wheel's turn up and down moves the columns sideways, as in Explorer's List
            .on_scroll(cx.listener(|this, ev: &ScrollEvent, window, cx| {
                let d = ev.delta.pixel_delta(window.line_height());
                if d.x.abs() > px(0.5) || d.y.abs() < px(0.5) {
                    return;
                }
                let base = this.scroll.0.borrow().base_handle.clone();
                let most = base.max_offset().x;
                let mut o = base.offset();
                o.x = (o.x + d.y).clamp(-most, px(0.));
                base.set_offset(o);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(div().relative().h_full().w(px(total)).children(stripes).children(columns))
            .into_any_element()
    }

    /// The width of each column of the List filled column by column: as wide as its longest name (with the icon and the padding),
    /// within limits, as Explorer's List is (issue 170: "each column could size to its contents"). A folder of more than
    /// `LIST_MEASURE_MOST` items has columns of one width: measuring every name would hold the window up. The widths are kept for
    /// the same names in the same order, rows per column, extension setting and text size.
    fn list_column_widths(&mut self, rows: usize, ext: ExtDisplay, chrome: f32, renaming: Option<(u32, String)>, window: &mut Window) -> Vec<f32> {
        let count = self.visible.len();
        let cols = count.div_ceil(rows.max(1));
        if count > LIST_MEASURE_MOST {
            let widths = vec![f32::from(self.grid_tile_w()); cols];
            return self.widen_for_rename(widths, rows, chrome, renaming, window);
        }
        let font_px = crate::settings::list_text_px(window);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.entries_gen, rows, ext, f32::from(font_px).to_bits(), chrome.to_bits(), &self.visible).hash(&mut h);
            self.renamed.as_ref().map(|(a, b)| (a.to_string(), b.to_string())).hash(&mut h);
            h.finish()
        };
        if let Some((k, w)) = &self.list_widths
            && *k == key
        {
            let widths = w.clone();
            return self.widen_for_rename(widths, rows, chrome, renaming, window);
        }
        let style = window.text_style();
        let mut widths = Vec::with_capacity(cols);
        for c in 0..cols {
            let mut most = 0f32;
            for vi in c * rows..((c + 1) * rows).min(count) {
                let Some(&ei) = self.visible.get(vi) else { break };
                let name = self.row_label(&self.entries[ei as usize], ext, self.renamed.as_ref());
                let w = window.text_system().layout_line(&name, font_px, &[style.to_run(name.len())], None).width;
                most = most.max(f32::from(w));
            }
            // icon 20, the gaps and padding around it and the name, and a little air
            widths.push((most + chrome).clamp(LIST_COL_MIN, LIST_COL_MAX));
        }
        self.list_widths = Some((key, widths.clone()));
        self.widen_for_rename(widths, rows, chrome, renaming, window)
    }

    /// The column of the item being renamed grows to hold the name being typed, and the columns after it move over
    /// (issue 4639: a short name kept its narrow column, so a longer new name scrolled out of the box while typing).
    /// Only that column is measured again: the kept widths above stay the names on disk, so a keystroke does not
    /// measure the whole folder. The column never shrinks under the width its names gave it.
    fn widen_for_rename(&self, mut widths: Vec<f32>, rows: usize, chrome: f32, renaming: Option<(u32, String)>, window: &mut Window) -> Vec<f32> {
        let Some((ei, typed)) = renaming else { return widths };
        let Some(vi) = self.visible.iter().position(|&i| i == ei) else { return widths };
        let font_px = crate::settings::list_text_px(window);
        let style = window.text_style();
        let w = window.text_system().layout_line(&typed, font_px, &[style.to_run(typed.len())], None).width;
        if let Some(col) = widths.get_mut(vi / rows.max(1)) {
            *col = rename_column_width(*col, f32::from(w), chrome);
        }
        widths
    }

    /// The width of every item of the List filled row by row, from the Size slider (issue 797: "names are truncated after only a few
    /// characters"): one of [`LIST_WIDTHS`], or at the last stop the longest name's, as wide as the view allows.
    fn list_cell_width(&mut self, room: f32, ext: ExtDisplay, chrome: f32, window: &mut Window) -> f32 {
        match LIST_WIDTHS.get(self.list_size as usize) {
            Some(&w) => w,
            None => self.list_fit_width(ext, chrome, window).min(room.max(LIST_COL_MIN)),
        }
    }

    /// The longest name of the folder as the List draws it, with the icon and the padding around it. Kept until the folder, the
    /// names or the text size change; a folder of more than `LIST_MEASURE_MOST` items gets the widest column of the List instead,
    /// as `list_column_widths` does.
    fn list_fit_width(&mut self, ext: ExtDisplay, chrome: f32, window: &mut Window) -> f32 {
        if self.visible.len() > LIST_MEASURE_MOST {
            return LIST_COL_MAX;
        }
        let font_px = crate::settings::list_text_px(window);
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (self.entries_gen, ext, f32::from(font_px).to_bits(), chrome.to_bits(), &self.visible).hash(&mut h);
            self.renamed.as_ref().map(|(a, b)| (a.to_string(), b.to_string())).hash(&mut h);
            h.finish()
        };
        if let Some((k, w)) = self.list_fit
            && k == key
        {
            return w;
        }
        let style = window.text_style();
        let mut most = 0f32;
        for &ei in &self.visible {
            let name = self.row_label(&self.entries[ei as usize], ext, self.renamed.as_ref());
            let w = window.text_system().layout_line(&name, font_px, &[style.to_run(name.len())], None).width;
            most = most.max(f32::from(w));
        }
        let w = (most + chrome).max(LIST_COL_MIN);
        self.list_fit = Some((key, w));
        w
    }

    /// The column of the List filled column by column under content x `x` (the nearest one).
    fn list_col_at(&self, x: f32) -> usize {
        self.list_cols.partition_point(|&(cx0, w)| cx0 + w < x).min(self.list_cols.len().saturating_sub(1))
    }

    /// Brings the item at `vi` into view after the selection moved by anything but the arrow keys, which call
    /// [`Self::reveal_list_column`] themselves: the same sideways scroll in the List filled column by column, so an item at the
    /// edge has its whole outline, or a row scroll in the other layouts.
    fn reveal_item(&mut self, vi: usize) {
        if self.list_rows > 0 {
            self.reveal_list_column(vi);
        } else {
            let row = if self.view_mode == ViewMode::Grid { self.grid_line_of(vi) } else { self.list_row(vi) };
            self.scroll.scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    /// Scrolls the List filled column by column so that the column of the visible index `vi` is in view.
    fn reveal_list_column(&mut self, vi: usize) {
        let rows = self.list_rows.max(1);
        let base = self.scroll.0.borrow().base_handle.clone();
        let width = f32::from(base.bounds().size.width);
        let Some(&(left, cw)) = self.list_cols.get(vi / rows) else { return };
        let right = left + cw + f32::from(GRID_GAP) + LIST_PAD_LEFT;
        let mut o = base.offset();
        let off = -f32::from(o.x);
        if left - LIST_PAD_LEFT < off {
            o.x = px(-(left - LIST_PAD_LEFT).max(0.));
        } else if width > 1. && right > off + width {
            o.x = px(-(right - width));
        } else {
            return;
        }
        base.set_offset(o);
    }

    pub fn set_view_mode(&mut self, m: ViewMode, cx: &mut Context<Self>) {
        self.set_layout(m, GridStyle::Tiles, cx)
    }

    /// View + grid look (Cards and List are grid styles).
    pub fn set_layout(&mut self, m: ViewMode, style: GridStyle, cx: &mut Context<Self>) {
        let style = if m == ViewMode::Grid { style } else { self.grid_style };
        if self.view_mode != m || self.grid_style != style {
            let was_photos = self.photos();
            self.view_mode = m;
            self.grid_style = style;
            // Photos groups by month (the headers are its months); what it put on it takes off again on leaving, one the user chose stays.
            // A None the user chose in Photos stays None (issue 3848): it is not the same as never having chosen.
            if self.photos() && self.group == GroupBy::None && !self.photo_group_off {
                self.group = GroupBy::Month;
                self.photo_group = true;
                self.rebuild_visible();
            } else if was_photos && !self.photos() && std::mem::take(&mut self.photo_group) && self.group == GroupBy::Month {
                self.group = GroupBy::None;
                self.rebuild_visible();
            }
            // (folding is the details list's: every item is back in the other views)
            if !self.collapsed.is_empty() {
                self.collapsed.clear();
                self.rebuild_visible();
            }
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            self.remember_layout(cx);
            cx.notify();
        }
    }

    /// A group's header line of the grouped Grid (and of Photos), `height` high.
    fn grid_header(&self, label: &SharedString, n: usize, row: usize, height: Pixels, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = label.to_string();
        let p = *p;
        h_flex()
            .id(("ggrp", row))
            .w_full()
            .h(height)
            .px_2()
            .gap_2()
            .items_end()
            .pb_1()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.text_secondary)
            .cursor_pointer()
            .hover(|s| s.text_color(p.text))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| this.select_group(&key, cx)))
            .child(self.group_arrow(label, cx))
            .child(crate::i18n::td(label))
            .child(div().text_color(p.text_tertiary).child(format!("{n}")))
            .child(div().flex_1().mb(px(6.)).h(px(1.)).bg(p.divider))
            .into_any_element()
    }

    /// The Photos layout's list lines (units, see `photos.rs`): the first unit asked for of a header or a row draws it whole, moved up
    /// by the units above it, and the rest of its units only keep its height (as the grouped Grid's slices do).
    fn render_photo_units(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let layout = self.photo_layout_now();
        let p = Palette::for_window(window);
        let hover_select = cx.global::<crate::settings::Settings>().select_on_hover;
        let scale = window.scale_factor();
        let step = GRID_SIZES[self.grid_size as usize].2;
        let unit = px(photos::UNIT);
        let mut out = Vec::with_capacity(range.len());
        let mut drawn = None;
        let mut g = GridCellCtx {
            hover_select,
            p,
            tile_w: px(photos::OTHER_W),
            row_h: px(photos::OTHER_PITCH),
            thumb_px: GRID_SIZES[0].2,
            style: GridStyle::Photos,
            visual_px: px(GRID_SIZES[0].2 as f32 * TILE_VISUAL),
            ext: ExtDisplay::from_settings(cx.global::<crate::settings::Settings>()),
            renamed: self.renamed.clone(),
            hover: p.hover,
            compare_marks: self.compare_marks(cx),
            heat_now: cx.global::<crate::settings::Settings>().heatmap.then(now_ms),
            a11y: window.is_a11y_active(),
        };
        for u in range {
            if u >= layout.total {
                break;
            }
            let li = layout.line_at(u);
            let line = &layout.lines[li];
            if drawn == Some(li) {
                out.push(div().w_full().h(unit).into_any_element());
                continue;
            }
            drawn = Some(li);
            let above = unit * (u - line.first) as f32;
            let whole: AnyElement = match &line.kind {
                photos::LineKind::Header(label, n) => self.grid_header(label, *n, li, unit * line.units as f32, &p, cx),
                photos::LineKind::Pics { items, height } => {
                    let mut r = div().relative().w_full().h(unit * line.units as f32);
                    for &(vi, x, w) in items {
                        // the thumbnail is asked for in steps of 64 px of the cell's long side, so a row that grows or shrinks a little
                        // as shapes become known does not ask for every picture again
                        let long = (w.max(*height) / 64.).ceil().max(1.) * 64.;
                        (g.tile_w, g.row_h, g.style) = (px(w), px(*height + 4.), GridStyle::Photos);
                        (g.visual_px, g.thumb_px) = (px(long), picture_px(step, px(long), scale));
                        if let Some(cell) = self.grid_cell(vi, Some(0), &g, window, cx) {
                            r = r.child(div().absolute().left(px(x)).top_0().child(cell));
                        }
                    }
                    r.into_any_element()
                }
                photos::LineKind::Others { items } => {
                    let mut r = div().relative().w_full().h(unit * line.units as f32);
                    for &(vi, x) in items {
                        (g.tile_w, g.row_h, g.style) = (px(photos::OTHER_W), px(photos::OTHER_PITCH), GridStyle::Tiles);
                        (g.visual_px, g.thumb_px) = (px(GRID_SIZES[0].2 as f32 * TILE_VISUAL), GRID_SIZES[0].2);
                        if let Some(cell) = self.grid_cell(vi, Some(0), &g, window, cx) {
                            r = r.child(div().absolute().left(px(x)).top_0().child(cell));
                        }
                    }
                    r.into_any_element()
                }
            };
            out.push(div().w_full().h(unit).child(div().relative().top(-above).w_full().child(whole)).into_any_element());
        }
        out
    }

    fn render_grid_rows(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // Like Details, answer uniform_list's height probes without building every tile in row zero.
        // Before asking for visible rows GPUI records the current padded viewport, even on resize.
        if range == (0..1) && !self.grid_grouped() && self.visible.len() > self.grid_cols.max(1) {
            let height = self.grid_row_h();
            if self.scroll.0.borrow().last_item_size.is_some_and(|s| s.item.height >= height * 2.) {
                return vec![div().w_full().h(height).into_any_element()];
            }
        }
        let hover_select = cx.global::<crate::settings::Settings>().select_on_hover;
        let alternating = cx.global::<crate::settings::Settings>().alternating_rows;
        let p = Palette::for_window(window);
        let cols = self.grid_cols.max(1);
        let (tile_w, row_h, thumb_px) = (self.grid_tile_w(), self.grid_row_h(), self.grid_thumb_px());
        let style = self.grid_style;
        let visual_px = match style {
            GridStyle::Tiles | GridStyle::Photos => px(thumb_px as f32 * TILE_VISUAL),
            GridStyle::Cards => px(60.),
            GridStyle::List => px(20.),
        };
        // the picture is asked for at the screen's pixels: at 150 % and more the tile shows more pixels than the size step's own,
        // and a folder (Windows' own picture of it) came out blurred (issue 253)
        let thumb_px = picture_px(thumb_px, visual_px, window.scale_factor());
        let ext = ExtDisplay::from_settings(cx.global::<crate::settings::Settings>());
        let renamed = self.renamed.clone();
        let mut out = Vec::with_capacity(range.len());
        let units = self.grid_grouped().then(|| self.grid_units_now());
        let (_, slice_h) = self.grid_slices();
        let compare_marks = self.compare_marks(cx);
        let mut g = GridCellCtx { hover_select, p, tile_w, row_h, thumb_px, style, visual_px, ext, renamed, hover: p.hover, compare_marks, heat_now: cx.global::<crate::settings::Settings>().heatmap.then(now_ms), a11y: window.is_a11y_active() };
        // the row of tiles (by its first tile) that the lines above have drawn already
        let mut drawn = None;
        for row in range {
            // (start, how many, the slice of the row) in the grouped Grid; a whole row of `cols` otherwise
            let (start, len, part) = match units.as_ref().map(|u| u.0.get(row).cloned()) {
                None => (row * cols, cols, None),
                Some(Some(GridUnit::Tiles { start, len, part })) => (start, len, Some(part)),
                Some(Some(GridUnit::Header(label, n))) => {
                    out.push(self.grid_header(&label, n, row, slice_h, &p, cx));
                    continue;
                }
                Some(None) => break,
            };
            // A row of tiles is several lines of the list (its slices). It is drawn ONCE, by the first of its lines that is asked
            // for, moved up by the slices above that line and not cut; its other lines only keep their height. (Until 1.0.0 every
            // slice drew the whole row cut to itself. Where two slices met on a pixel's middle both drew that pixel row, and a
            // hovered or selected tile's fill and outline came out twice there: a thin lighter line across the tile at 150 %
            // scaling, 45 or 90 px under its top in the reporter's pictures, which is one and two slices. Issue 363.)
            if part.is_some() && drawn == Some(start) {
                out.push(div().w_full().h(slice_h).into_any_element());
                continue;
            }
            drawn = Some(start);
            // Settings → "Alternating row colors", in the List look: every other line of tiles. `start / cols` is the line's number
            // in the ungrouped grid and goes up by one per line inside a group, so the shading does not move when the list scrolls.
            let (striped, hover) = list_line(&p, style == GridStyle::List && alternating, (start / cols) % 2 == 1);
            g.hover = hover;
            let mut r = h_flex()
                .relative()
                .w_full()
                .h(self.grid_row_h())
                .gap(GRID_GAP)
                .items_start()
                .when(striped, |d| d.child(list_stripe(&p, row_h).top_0().left_0().right_0()));
            for c in 0..len {
                let Some(cell) = self.grid_cell(start + c, part, &g, window, cx) else { break };
                r = r.child(cell);
            }
            match part {
                None => out.push(r.into_any_element()),
                Some(part) => out.push(div().w_full().h(slice_h).child(div().relative().top(-(slice_h * part as f32)).w_full().child(r)).into_any_element()),
            }
        }
        out
    }

    /// One tile of the grid, in any of its looks, for the visible index `vi` (`part`: the slice of its row in the grouped Grid).
    fn grid_cell(&mut self, vi: usize, part: Option<usize>, g: &GridCellCtx, window: &mut Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let GridCellCtx { p, tile_w, thumb_px, style, visual_px, ext: ext_display, .. } = *g;
        let list_text = crate::settings::list_text_px(window);
        let renamed = &g.renamed;
        let &ei = self.visible.get(vi)?;
        // a folder's size on its card, as the Size column has it (issue 568): measured with Settings › "Calculate folder sizes",
        // otherwise only one measured already
        // (a folder's size for a card, and for a tile with the size line on)
        let card_dir_size: Option<String> = ((style == GridStyle::Cards || (style == GridStyle::Tiles && crate::settings::tile_size_line()))
            && self.entries[ei as usize].is_dir()
            && !self.location().path().is_some_and(crate::archive_view::is_browsable_path))
        .then(|| self.path_of(ei))
        .flatten()
        .and_then(|path| {
            let calc = self.folder_sizes_here(cx) || cx.global::<crate::settings::Settings>().folder_sizes_everything;
            let on_disk = cx.global::<crate::settings::Settings>().folder_size_on_disk;
            if calc { self.folder_size(path, cx).shown(on_disk) } else { self.folder_sizes.get(&path).and_then(|z| z.shown(on_disk)) }
        });
        let e = &self.entries[ei as usize];
        let selected = self.selected.contains(&ei);
        let cat = self.parent_of(ei).map(|d| d.to_path_buf()).map_or_else(|| icons::category(e), |d| self.images.update(cx, |c, cx| c.entry_category(&d, e, cx)));
        // (hidden, a cloud file not on this PC, or cut: issue 201)
        let dim = e.is_hidden() || e.is_cloud_placeholder() || (crate::cut_marks::any() && self.path_of(ei).is_some_and(|p| crate::cut_marks::is_cut(&p)));
        // Settings → "Show thumbnails" off (or, for the List layout alone, its "in the List layout too"): the file type's icon
        // instead of a preview
        let thumbs_on = {
            let s = cx.global::<crate::settings::Settings>();
            s.show_thumbnails && (style != GridStyle::List || s.list_thumbnails)
        };
        // the pixels the picture's box has on this screen: a picture that comes bigger is made to fit them (issue 253)
        let box_px = (f32::from(visual_px) * window.scale_factor()).ceil() as u32;
        let thumb = self.parent_of(ei).map(|d| d.to_path_buf()).and_then(|d| {
            self.images.update(cx, |c, cx| {
                if thumbs_on {
                    c.thumbnail_fit(&d, e, thumb_px, box_px, cx)
                } else {
                    // (the tile's own size: the 32 px list icon stretched over a tile was blurred, issue 253)
                    c.icon_sized(&d, e, thumb_px, cx)
                }
            })
        });
        // an item of a shell folder with no file on disk (a phone's, through Windows' portable devices): the shell's own picture of it
        // by its parsing name, a photo's or a video's thumbnail as Explorer shows it (issue 1192: only the type's icon was drawn)
        let thumb = thumb.or_else(|| {
            if !thumbs_on || !matches!(self.location(), Location::Shell { .. }) || !matches!(cat, Category::Image | Category::Video) {
                return None;
            }
            let item = self.shell_items.get(ei as usize).filter(|it| it.fs_path.is_none())?;
            let parsing = item.parsing.clone();
            self.images.update(cx, |c, cx| c.shell_icon_ui(&parsing, thumb_px, cx))
        });
        // Settings › "Windows' icons while pictures load": until the tile's own picture comes, Windows' icon for the type (one for
        // every plain folder, one per file type) instead of ours
        let placeholder = thumb.is_none() && cx.global::<crate::settings::Settings>().windows_placeholder_icons.applies(e.is_dir());
        let thumb = if placeholder {
            self.parent_of(ei).map(|d| d.to_path_buf()).and_then(|d| self.images.update(cx, |c, cx| c.windows_icon(&d, e, thumb_px, cx)))
        } else {
            thumb
        };
        let is_thumb = icons::has_thumbnail(e) && !placeholder;
        // The Photos layout draws a picture at its row's own size, not in a square box (`photo_cell`).
        if style == GridStyle::Photos && !e.is_dir() && matches!(cat, Category::Image | Category::Video) {
            return Some(self.photo_cell(vi, ei, part, thumb, is_thumb, cat, dim, g, cx));
        }
        // a tagged item keeps the color of its first tag as a dot on its icon's corner (the sidebar tree and the Details list have
        // it too: issue 1011)
        let tag_dot = self.path_of(ei).and_then(|p| crate::tags::first_color(&p, cx));
        // (and the picture's own drawn size inside the square box: the corner play mark sits on the picture, not on the box)
        let (visual, drawn_px, pic): (AnyElement, Pixels, (Pixels, Pixels)) = match thumb {
            Some(im) => {
                // The picture's own proportions, fitted to the square box by hand: a portrait picture (a phone's video) kept the box's
                // width and took its height from its proportions, out of the tile, whatever `ObjectFit::Contain` was asked for.
                let size = im.size(0);
                let (iw, ih) = ((size.width.0 as f32).max(1.0), (size.height.0 as f32).max(1.0));
                let (fw, fh) = if iw >= ih { (visual_px, visual_px * (ih / iw)) } else { (visual_px * (iw / ih), visual_px) };
                // an animated pack icon needs an element id: GPUI keeps the frame it is on in that element's state
                let animated = im.frame_count() > 1;
                let pic = img(im).w(fw).h(fh).flex_shrink_0().object_fit(ObjectFit::Contain).when(is_thumb, |i| i.rounded(px(4.)));
                let pic = if animated { pic.id(("anim-icon", ei as usize)).into_any_element() } else { pic.into_any_element() };
                (pic, visual_px, (fw, fh))
            }
            None => (
                crate::settings::loading_icon(icons::icon_for(cat), visual_px * 0.6, theme::kind_color(cat, p.dark), e.is_dir()),
                visual_px * 0.6,
                (visual_px, visual_px),
            ),
        };
        let visual = faded(visual, dim, drawn_px);
        // a video's thumbnail looked like a picture's: a small play mark in its corner (issue 452)
        let (badge, corner) = {
            let s = cx.global::<crate::settings::Settings>();
            (s.video_badge, s.video_badge_corner)
        };
        let visual = if is_thumb && cat == icons::Category::Video && style != GridStyle::List && badge {
            // the corner's mark: small, in the bottom-left corner of the picture itself (the picture is centred in the square box)
            let (mark, at) = if corner {
                let mark = (visual_px * 0.16).max(px(14.));
                let inset = (mark * 0.3).max(px(3.));
                let left = (visual_px - pic.0) / 2. + inset;
                let top = (visual_px + pic.1) / 2. - mark - inset;
                (mark, Some((left, top)))
            } else {
                ((visual_px * 0.28).max(px(16.)), None)
            };
            let play = div()
                .size(mark)
                .rounded_full()
                .bg(gpui_kit::black().opacity(0.55))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(L::Play).size(mark * 0.55).text_color(gpui_kit::white()));
            div()
                .relative()
                // (the box's own size, as in faded(): without it a picture taller than wide grew out of its tile, issue 298 again)
                .size(visual_px)
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(visual)
                // (in the middle: the picture is centred in its square box, so a corner of the box can be off a wide video's
                // picture, and the middle never is; the corner one is placed on the picture's own corner)
                .child(match at {
                    Some((left, top)) => div().absolute().left(left).top(top).child(play),
                    None => div().absolute().inset_0().flex().items_center().justify_center().child(play),
                })
                .into_any_element()
        } else {
            visual
        };
        // Settings › "The app's icon on thumbnails" (discussion 1282, off by default): the icon Windows gives the file's type, small
        // in the picture's bottom-right corner, so a PSD whose thumbnail looks like a JPEG's says which app opens it. One per type,
        // made once and kept by the image cache.
        let app_badge = is_thumb && style != GridStyle::List && cx.global::<crate::settings::Settings>().thumb_app_badge;
        let visual = match app_badge.then(|| self.parent_of(ei).map(|d| d.to_path_buf())).flatten() {
            Some(dir) => {
                let ent = self.entries[ei as usize].clone();
                match self.images.update(cx, |c, cx| c.windows_icon(&dir, &ent, 32, cx)) {
                    Some(icon) => {
                        let mark = (visual_px * 0.2).max(px(16.));
                        let inset = (mark * 0.2).max(px(2.));
                        let left = (visual_px + pic.0) / 2. - mark - inset;
                        let top = (visual_px + pic.1) / 2. - mark - inset;
                        div()
                            .relative()
                            .size(visual_px)
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .child(visual)
                            .child(div().absolute().left(left).top(top).child(img(icon).size(mark).object_fit(ObjectFit::Contain)))
                            .into_any_element()
                    }
                    None => visual,
                }
            }
            None => visual,
        };
        let overlay = self.overlay_of(ei, visual_px, cx);
        let e = &self.entries[ei as usize];
        let visual = download_marked(link_marked(visual, visual_px, e.link, overlay), self.part_frac(ei));
        let rename_input = self.renaming.as_ref().filter(|(i, _)| *i == ei).map(|(_, inp)| inp.clone());
        let renaming_here = rename_input.is_some();
        let label: AnyElement = match rename_input {
            // Auto-growing multi-line rename box in Grid Tiles (issue 1700): floats over the bottom of the tile
            // (and any row below) without shifting neighbouring tiles.
            Some(RenameInput::Multi(inp)) => {
                let box_el = RenameInput::Multi(inp.clone()).capture_rtl_actions(div()
                    .absolute()
                    .top(px(-2.))
                    .left_0()
                    .right_0()
                    .occlude()
                    .rounded(px(4.))
                    .bg(p.card_bg)
                    .border_1()
                    .border_color(p.accent)
                    .capture_key_down({
                        let input = inp.clone();
                        cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                            let k = &ev.keystroke;
                            if k.key == "tab" && !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform {
                                cx.stop_propagation();
                                this.rename_step(!k.modifiers.shift, window, cx);
                                return;
                            }
                            if k.key == "enter" && k.modifiers.shift && !k.modifiers.control && !k.modifiers.alt && !k.modifiers.platform {
                                cx.stop_propagation();
                                this.commit_rename(window, cx);
                                return;
                            }
                            crate::rtl::handle_key_down(&input, ev, cx);
                        })
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // several items renamed at once: the right button inserts a number or a date (issue 435)
                    .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                            this.multi_rename_menu(window, cx);
                        }
                    }))
                    // a press anywhere else applies the new name, as in Explorer (issue 180)
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                    .child(crate::rtl::selection(&inp, list_text, crate::text_menu::textarea(&inp).appearance(false).xsmall().text_size(list_text).line_height(px(self.name_line))));
                div().w_full().min_h(px(self.name_line)).relative().child(deferred(box_el).with_priority(1)).into_any_element()
            }
            // the text stays where the label was: centered, the label's size
            Some(RenameInput::Single(inp)) => RenameInput::Single(inp.clone()).capture_rtl_actions(div()
                .capture_key_down({
                    let input = inp.clone();
                    cx.listener(move |_, ev: &KeyDownEvent, _, cx| crate::rtl::handle_key_down(&input, ev, cx))
                }))
                .w_full()
                .h(px(24.))
                // the label's line is shorter than the box: center the box on it
                .mt(px(-4.))
                .rounded(px(4.))
                .bg(p.card_bg)
                .border_1()
                .border_color(p.accent)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // several items renamed at once: the right button inserts a number or a date (issue 435)
                // (in the capture phase: the text box takes the right button itself; opened on the release, as the list's own menu is)
                .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if this.multi.is_some() && ev.button == MouseButton::Right {
                        cx.stop_propagation();
                    }
                }))
                .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                    if this.multi.is_some() && ev.button == MouseButton::Right {
                        cx.stop_propagation();
                        this.multi_rename_menu(window, cx);
                    }
                }))
                // a press anywhere else applies the new name, as in Explorer (issue 180)
                .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                .child(crate::rtl::selection(&inp, list_text, crate::text_menu::input(&inp).appearance(false).small().px_1().text_size(list_text).text_center().mt(px(-GRID_RENAME_LIFT))))
                .into_any_element(),
            // a right-to-left name is split into its two lines here (issue 115: wrapped by GPUI, a long Persian name came out one
            // letter per line)
            None if crate::rtl::has_rtl(&e.name) => div()
                .w_full()
                .text_size(list_text)
                .line_height(px(self.name_line))
                .text_center()
                .when(dim, |d| d.opacity(0.6))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true))
                .children(rtl_grid_lines(&self.row_label(e, ext_display, renamed.as_ref()), tile_w - px(12.), window).into_iter().map(|line| {
                    div().w_full().whitespace_nowrap().overflow_hidden().text_ellipsis().child(crate::rtl::display_text(&line))
                }))
                .into_any_element(),
            None => div()
                .w_full()
                .text_size(list_text)
                .line_height(px(self.name_line))
                .text_center()
                .line_clamp(2 + extra_name_lines())
                // a name longer than two lines ends in "…": without this the second line holds everything that is left and is
                // cut at both ends by the tile ("ding Page HTML Tem"), which reads as a broken name
                .text_ellipsis()
                .when(dim, |d| d.opacity(0.6))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true))
                .child(crate::rtl::display_text(&self.row_label(e, ext_display, renamed.as_ref())))
                .into_any_element(),
        };
        let facts = (style == GridStyle::Cards).then(|| {
            let mut f = vec![icons::type_label(e).to_string()];
            if !e.is_dir() {
                f.push(format::size(e.size));
            } else if let Some(size) = card_dir_size.clone() {
                f.push(size);
            }
            f.push(format::datetime(e.modified_ms));
            f
        });
        // Settings › "Size under the name" (discussion 529): a file's size, a folder's when it is known
        let size_line = (style == GridStyle::Tiles && !renaming_here && crate::settings::tile_size_line())
            .then(|| if e.is_dir() { card_dir_size.clone() } else { Some(format::size(e.size)) })
            .flatten()
            .map(|s| div().w_full().text_xs().line_height(px(self.name_line)).text_center().text_color(p.text_tertiary).whitespace_nowrap().child(s));
        let name_text = crate::rtl::display_text(&self.row_label(e, ext_display, renamed.as_ref()));
        // the mark of a compared split tab (Shift+F2) in the cell's own space, beside the name: in a corner it covered the name or
        // the picture (issue 1889). Only a Photos picture, which fills its whole cell, keeps it in the corner (see `finish_cell`).
        let mark = g.compare_marks.as_ref().and_then(|m| self.compare_mark_of(m, ei)).map(|m| compare::badge(m, vi));
        let beside_name = |label: AnyElement, mark: Option<Stateful<Div>>| -> AnyElement {
            match mark {
                // (the name's own width, so that the mark and the name are centred together under the picture)
                Some(m) => h_flex().w_full().justify_center().items_start().child(m.mt(px(1.))).child(div().flex_shrink_1().min_w_0().child(label)).into_any_element(),
                None => label,
            }
        };
        // Settings › "Show checkboxes when selecting items" in every layout, not only Details (issues 650, 667)
        let show_checkboxes = cx.global::<crate::settings::Settings>().show_checkboxes;
        // (in the List the checkbox sits in the row ahead of the icon, as in Details: dropping it while renaming moved
        // the icon and the edit box to the left, issue 831)
        let list_check = (show_checkboxes && style == GridStyle::List).then(|| self.selection_check(vi, selected, "cellgrp", &p, cx));
        let corner_check = (show_checkboxes && !renaming_here && style != GridStyle::List).then(|| self.selection_check(vi, selected, "cellgrp", &p, cx));
        // (the rename box replaces the name line; the picture stays where it was: it was an empty box, discussion 610)
        let base = if style != GridStyle::Tiles && renaming_here {
            // the rename box replaces the name line
            let inp = self.renaming.as_ref().map(|(_, i)| i.clone()).unwrap();
            let icon_box = if style == GridStyle::Cards { visual_px + px(4.) } else { visual_px };
            h_flex()
                .px_2()
                .map(|d| if style == GridStyle::Cards { d.gap_3() } else { d.gap_2() })
                .items_center()
                .children(list_check)
                .child(div().size(icon_box).flex_shrink_0().relative().flex().items_center().justify_center().child(visual).when_some(tag_dot, |d, c| d.child(crate::tags::corner_dot(c, p.card_bg))))
                .child(
                // the box grows both ways, by its border and padding, so the text keeps the name's place and the name's width
                // (grown only to the left, it was 5 px too narrow and the box scrolled a name that still fitted: issue 1778)
                inp.capture_rtl_actions(div())
                    .flex_1()
                    .h(px(24.))
                    .ml(px(-RENAME_INSET))
                    .mr(px(-(RENAME_INSET + 2.)))
                    .px(px(RENAME_INSET - 1.))
                    .rounded(px(4.))
                    .bg(p.card_bg)
                    .border_1()
                    .border_color(p.accent)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // several items renamed at once: the right button inserts a number or a date (issue 435)
                    // (in the capture phase: the text box takes the right button itself; opened on the release, as the list's own menu is)
                    .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                            this.multi_rename_menu(window, cx);
                        }
                    }))
                    // a press anywhere else applies the new name, as in Explorer (issue 180)
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                    // (the label's size: the kit's small box writes 14 px, and with File Explorer's measures the name is 12, so it
                    // grew while it was being renamed)
                    .child(inp.render_single(Some(list_text), px(RENAME_TEXT_LIFT), false, false)),
            )
        } else {
            match style {
            // (compact: the 4 px around the picture, the gap under it and half the cell's padding go, see COMPACT_TILE_SAVE)
            GridStyle::Tiles if crate::settings::compact_items() => {
                v_flex().px_1().py(px(2.)).items_center().child(div().size(visual_px).relative().flex().items_center().justify_center().child(visual).when_some(tag_dot, |d, c| d.child(crate::tags::corner_dot(c, p.card_bg)))).child(beside_name(label, mark)).children(size_line)
            }
            // (Photos has no tile of this kind: its pictures are `photo_cell`s, what is not a picture is drawn as Tiles)
            GridStyle::Tiles | GridStyle::Photos => v_flex()
                .p_1()
                .gap_1()
                .items_center()
                .child(div().size(visual_px + px(4.)).relative().flex().items_center().justify_center().child(visual).when_some(tag_dot, |d, c| d.child(crate::tags::corner_dot(c, p.card_bg))))
                .child(beside_name(label, mark))
                .children(size_line),
            GridStyle::Cards => h_flex()
                .px_2()
                .gap_3()
                .items_center()
                .child(div().size(visual_px + px(4.)).flex_shrink_0().relative().flex().items_center().justify_center().child(visual).when_some(tag_dot, |d, c| d.child(crate::tags::corner_dot(c, p.card_bg))))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(CARD_LINE_GAP))
                        // (with Explorer's measures the name is in the list's 12 px and not heavier, as Explorer's Content and Tiles views write it)
                        .child(div().map(|d| if crate::settings::explorer_metrics() { d.text_size(px(12.)) } else { d.text_sm().font_weight(FontWeight::MEDIUM) }).line_height(px(CARD_NAME_LINE)).whitespace_nowrap().overflow_hidden().text_ellipsis().when(dim, |d| d.opacity(0.6)).on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true)).child(name_text.clone()))
                        .children(facts.unwrap_or_default().into_iter().map(|t| div().text_xs().line_height(px(CARD_FACT_LINE)).text_color(p.text_secondary).whitespace_nowrap().overflow_hidden().text_ellipsis().child(t))),
                )
                .children(mark),
            GridStyle::List => h_flex()
                .px_2()
                .gap_2()
                .items_center()
                .children(list_check)
                .child(div().size(visual_px).flex_shrink_0().relative().flex().items_center().justify_center().child(visual).when_some(tag_dot, |d, c| d.child(crate::tags::corner_dot(c, p.card_bg))))
                .child({
                    // a name too long for the tile is cut before its extension, which stays in view (issue 170: "some names are cut
                    // off before I can see the .safetensors extension")
                    let shown = self.row_label(e, ext_display, renamed.as_ref());
                    let (stem, ext) = split_for_ellipsis(&shown, e.is_dir());
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .text_size(list_text)
                        .whitespace_nowrap()
                        .when(dim, |d| d.opacity(0.6))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true))
                        .child(div().min_w_0().overflow_hidden().text_ellipsis().child(crate::rtl::display_text(stem)))
                        .when(!ext.is_empty(), |d| d.child(div().flex_shrink_0().child(ext.to_string())))
                })
                .children(mark),
        }
        };
        let a11y = (name_text.to_string(), g.a11y.then(|| a11y_item_description(e, card_dir_size.as_deref())));
        Some(self.finish_cell(base, vi, ei, part, g, corner_check, false, renaming_here, a11y, cx))
    }

    /// One picture of the Photos layout: its thumbnail over the whole cell (`g.tile_w` by `g.row_h - 4`, which the layout made the
    /// picture's own shape, so nothing is cropped but a pixel or two), a play mark on a video, the checkbox and the selection ring.
    /// `real`: `thumb` is the picture's own thumbnail, whose shape the layout learns (not Windows' icon while it is made).
    #[allow(clippy::too_many_arguments)]
    fn photo_cell(&mut self, vi: usize, ei: u32, part: Option<usize>, thumb: Option<Arc<RenderImage>>, real: bool, cat: Category, dim: bool, g: &GridCellCtx, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = g.p;
        let (w, h) = (g.tile_w, g.row_h - px(4.));
        let selected = self.selected.contains(&ei);
        let renaming_here = self.renaming.as_ref().is_some_and(|(i, _)| *i == ei);
        let centered = |inner: AnyElement| div().size_full().flex().items_center().justify_center().rounded(px(4.)).bg(p.tile_bg).child(inner).into_any_element();
        let visual: AnyElement = match thumb {
            Some(im) if real => {
                let size = im.size(0);
                self.note_photo_aspect(ei, (size.width.0 as f32).max(1.) / (size.height.0 as f32).max(1.));
                img(im).size_full().object_fit(ObjectFit::Cover).rounded(px(4.)).into_any_element()
            }
            // (Windows' icon for the type while the picture is made: small and in the middle, not stretched over the cell)
            Some(im) => centered(img(im).size(px(40.)).object_fit(ObjectFit::Contain).into_any_element()),
            None => centered(crate::settings::loading_icon(icons::icon_for(cat), w.min(h) * 0.4, theme::kind_color(cat, p.dark), false)),
        };
        let show_checkboxes = cx.global::<crate::settings::Settings>().show_checkboxes;
        let corner_check = (show_checkboxes && !renaming_here).then(|| self.selection_check(vi, selected, "cellgrp", &p, cx));
        let rename_input = self.renaming.as_ref().filter(|(i, _)| *i == ei).map(|(_, inp)| inp.clone());
        let base = div()
            .relative()
            .overflow_hidden()
            .rounded(px(4.))
            .child(div().size_full().when(dim, |d| d.opacity(0.6)).child(visual))
            .when(cat == Category::Video, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(6.))
                        .bottom(px(6.))
                        .size(px(22.))
                        .rounded_full()
                        .bg(gpui_kit::black().opacity(0.55))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(L::Play).size(px(12.)).text_color(gpui_kit::white())),
                )
            })
            // (the picture hides the cell's own fill: the selection is drawn over it)
            .when(selected && !renaming_here, |d| d.child(div().absolute().inset_0().rounded(px(4.)).border_2().border_color(p.accent).bg(p.selection)))
            // F2: the name box sits along the picture's bottom edge
            .when_some(rename_input, |d, inp| {
                d.child(
                    inp.capture_rtl_actions(div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(24.))
                        .rounded(px(4.))
                        .bg(p.card_bg)
                        .border_1()
                        .border_color(p.accent)
                        .capture_key_down({
                            let input = inp.clone();
                            cx.listener(move |_, ev: &KeyDownEvent, _, cx| input.handle_rtl_key_down(ev, cx))
                        }))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // a press anywhere else applies the new name, as in Explorer (issue 180)
                        .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                        .child(inp.render_single(None, px(0.), true, true)),
                )
            });
        // (a picture reads as any other item: its name, then what it is, its size and date)
        let a11y = {
            let e = &self.entries[ei as usize];
            let ext = ExtDisplay::from_settings(cx.global::<crate::settings::Settings>());
            (crate::rtl::display_text(&self.row_label(e, ext, self.renamed.as_ref())), g.a11y.then(|| a11y_item_description(e, None)))
        };
        self.finish_cell(base, vi, ei, part, g, corner_check, true, renaming_here, a11y, cx).flex_shrink_0()
    }

    /// What every tile of the grid shares once its inside is made (`base`): its box, selection look, mouse and drag handling.
    #[allow(clippy::too_many_arguments)]
    fn finish_cell(&self, base: Div, vi: usize, ei: u32, part: Option<usize>, g: &GridCellCtx, corner_check: Option<Stateful<Div>>, mark_in_corner: bool, renaming_here: bool, a11y: (String, Option<String>), cx: &mut Context<Self>) -> Stateful<Div> {
        let GridCellCtx { hover_select, p, tile_w, row_h, hover, .. } = *g;
        let e = &self.entries[ei as usize];
        let selected = self.selected.contains(&ei);
        let is_cursor = self.cursor == Some(vi);
        // the mark of a compared split tab (Shift+F2) on a Photos picture: in the top right corner, as the checkbox is in the top left
        // one (the picture is the whole cell; the other tiles have it beside the name)
        let compare_mark = mark_in_corner.then(|| g.compare_marks.as_ref().and_then(|m| self.compare_mark_of(m, ei)).map(|m| compare::badge(m, vi))).flatten();
        let cell = base
            .id(("cell", vi))
            // the same reading as a Details row (see `render_rows`): the name, then what the file is, its size and date
            .role(Role::ListBoxOption)
            .aria_label(a11y.0)
            .when_some(a11y.1, |d, description| d.aria_description(description))
            .aria_selected(selected)
            .when(is_cursor, |d| d.aria_active_descendant())
            .group("cellgrp")
            .when(hand_cursor(cx.global::<crate::settings::Settings>().single_click, e.is_dir()), |d| d.cursor_pointer())
            .w(tile_w)
            .h(row_h - px(4.))
            .when_some(corner_check, |d, c| d.relative().child(div().absolute().top(px(5.)).left(px(5.)).child(c)))
            .when_some(compare_mark, |d, m| d.relative().child(div().absolute().top(px(5.)).right(px(5.)).child(m)))
            .rounded(theme::RADIUS)
            // tiles: quiet fill + a thin accent outline (a pill would read as a crop)
            // (while it is renamed the text box's frame is the only one: two frames, one inside the other, discussion 610)
            .when(selected && !renaming_here, |d| d.bg(p.selection).border_1().border_color(p.selection_border))
            .when(selected && renaming_here, |d| d.bg(p.selection).border_1().border_color(transparent_black()))
            .when(!selected, |d| d.border_1().border_color(transparent_black()))
            // the keyboard focus walked off the selection (Ctrl+arrows): the outline alone
            .when(is_cursor && !selected && self.focus_walk, |d| d.border_1().border_color(p.selection_border))
            // the "Recent changes heatmap" (Sort and group menu): the tile's whole box, under the hover
            .when_some(g.heat_now.filter(|_| !selected).and_then(|now| entry_heat(e, now, p.dark)), |d, h| d.bg(h))
            .when(!selected && part.is_none(), |d| d.hover(|s| s.bg(hover)))
            .when(!selected && part.is_some() && self.grid_hover.is_some_and(|(h, _)| h == vi), |d| d.bg(hover))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_row_mouse_down(vi, ev, window, cx)),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, ev: &MouseUpEvent, _, cx| this.on_row_mouse_up(vi, ev, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, window, cx| this.on_row_right_down(vi, Some(ev.position), window, cx)),
            )
            .on_mouse_down(MouseButton::Middle, cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.middle_open(vi, ev.modifiers.shift, ev.position, cx)))
            .when_some(self.path_of(ei), |d, path| file_drop_target(d, path, e.is_dir(), &p, Some(cx.entity().downgrade())))
            // Settings → "Select files and folders on hover"; in a sliced row the tile's fill follows the whole tile.
            .on_hover(cx.listener(move |this, on: &bool, window, cx| {
                let sliced = part.is_some();
                this.cell_hover(vi, *on, sliced, hover_select, window, cx);
            }));
        cell
    }

    /// Settings › "Show checkboxes when selecting items": the box of item `vi`, ticked while it is selected, shown while the pointer
    /// is over its row or tile (`group`); a press on it adds the item to the selection or takes it out.
    fn selection_check(&self, vi: usize, selected: bool, group: &'static str, p: &Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(("chk", vi))
            .size(px(16.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .border_1()
            .when(selected, |d| d.bg(p.accent).border_color(p.accent))
            // (a field of its own behind the empty box: on a picture's thumbnail an empty outline alone was lost)
            .when(!selected, |d| d.bg(p.card_bg).border_color(p.text_tertiary).invisible().group_hover(group, |s| s.visible()))
            .when(selected, |d| d.child(Icon::new(L::Check).size(px(11.)).text_color(p.accent_text)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let Some(&ei) = this.visible.get(vi) else { return };
                    if !this.selected.remove(&ei) {
                        this.selected.insert(ei);
                    }
                    this.cursor = Some(vi);
                    this.anchor = Some(vi);
                    // (nothing of an earlier press on this item is left for a release to act on)
                    this.drag_origin = None;
                    this.first_click = None;
                    cx.notify();
                }),
            )
            // the release is the box's too: the row's or cell's own would take it as the end of a press on the item
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    fn on_row_mouse_down(&mut self, vi: usize, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        crate::hover_tip::press(cx);
        // (a press on an item of a window that is not in front leaves it there until the press is not a drag: issue 169)
        rf_win::press_activate::press_on_item();
        // before anything changes: was this the only selected item, in a focused, active list?
        let on_name = std::mem::take(&mut self.name_hit);
        let on_icon = std::mem::take(&mut self.icon_hit);
        let on_text = std::mem::take(&mut self.text_hit);
        let was_renaming = self.renaming.is_some();
        let had_focus = window.is_window_active() && self.focus.is_focused(window);
        let was_only = self.visible.get(vi).is_some_and(|ei| self.selected.len() == 1 && self.selected.contains(ei));
        let was_selected = self.visible.get(vi).is_some_and(|ei| self.selected.contains(ei));
        self.slow_click = None;
        self.hover_pick = None;
        // a press on another item applies the name being typed, as Explorer does (issue 180: "With Windows Explorer you could just
        // click anywhere on the window for the changes to be applied"); it was thrown away
        self.commit_rename_if_open(window, cx);
        window.focus(&self.focus, cx);
        let Some(&ei) = self.visible.get(vi) else { return };
        let plain = !ev.modifiers.control && !ev.modifiers.shift;
        // Settings → "Open items with a single click"
        let single = self.opens_on_single_click(ei, cx);
        // A second click opens only what the first click of the pair was made on (`completes_double`). Otherwise it is a click like
        // any other: it selects.
        let name = self.entries[ei as usize].name.clone();
        // Clicks come in pairs, as Windows counts them: the third quick click starts a new pair (issue 197: clicking fast through
        // nested folders stopped at the second one, its third and fourth clicks were taken for a triple and a quadruple click).
        let second = is_second_click(ev.click_count);
        let double = second && completes_double(self.first_click.as_ref(), self.load_serial, Some(&name));
        self.first_click = (!second).then(|| FirstClick { load: self.load_serial, name: Some(name) });
        if !second {
            self.col_pick = None;
        }
        if second && !double {
            // (it landed on this row because the listing changed under the pointer: the user did not aim at it, so it does not even
            // select it; after a click in another column it is that item's double click)
            self.finish_col_pick(cx);
            return;
        }
        if plain && double && ev.modifiers.alt {
            // Alt+double click shows the item's Properties, as in File Explorer (issue 1407: it opened the item)
            self.select_only(vi);
            self.properties(cx);
            return;
        }
        // Ctrl+double-click on a folder opens a new tab through the middle-click path (discussion 3256); on a file it is the
        // ordinary double-click open. Computed before any &mut call, so the borrow of the entry stays before them.
        let folderish = self.path_of(ei).is_some_and(|p| self.entries[ei as usize].is_dir() || is_lnk(&p));
        match ctrl_double_action(cx.global::<crate::settings::Settings>().ctrl_double_new_tab, ev.modifiers.control, double, self.picking, folderish) {
            CtrlDouble::NewTab => {
                self.middle_open(vi, ev.modifiers.shift, ev.position, cx);
                return;
            }
            CtrlDouble::OpenEntry => {
                self.select_only(vi);
                self.open_entry(ei, cx);
                return;
            }
            CtrlDouble::Ordinary => {}
        }
        if plain && double {
            // with "open with a single click" the first release has opened it already: a double click out of habit must not start
            // a program twice
            if !single {
                self.select_only(vi);
                self.open_entry(ei, cx);
            }
            return;
        }
        if ev.modifiers.shift && ev.modifiers.control {
            let anchor = self.anchor.unwrap_or(vi);
            self.focus_walk = false;
            self.cursor = Some(add_between(&mut self.selected, &self.visible, anchor, vi));
            self.anchor = Some(anchor);
            self.reveal_item(vi);
        } else if ev.modifiers.shift {
            let anchor = self.anchor.unwrap_or(vi);
            self.select_range(anchor, vi);
            self.anchor = Some(anchor);
            self.reveal_item(vi);
        }
        // What the release does when the press did not become a drag (Explorer): a Ctrl press on a selected item and a plain press
        // inside a selection of several keep the selection while the press may still become a drag of it (issue 220: Ctrl and a drag
        // of a selected file let go of the file before the drag began); the release then takes the one item out, or leaves it alone.
        let mut on_release = Release::Nothing;
        if ev.modifiers.shift {
            // (done above)
        } else if ev.modifiers.control {
            if self.selected.contains(&ei) {
                on_release = Release::Deselect(ei);
            } else {
                self.selected.insert(ei);
            }
            self.cursor = Some(vi);
            self.anchor = Some(vi);
            self.focus_walk = false;
            self.reveal_item(vi);
        } else if !self.selected.contains(&ei) {
            self.select_only(vi);
            self.reveal_item(vi);
        } else {
            // Clicking inside an existing multi-selection keeps it (so it can be dragged).
            self.cursor = Some(vi);
            self.focus_walk = false;
            self.reveal_item(vi);
            if self.selected.len() > 1 {
                on_release = Release::SelectOnly;
            }
        }
        let band = row_press_band(self.view_mode, on_name || on_icon || on_text, was_selected, cx.global::<crate::settings::Settings>().row_selection_box, plain);
        self.drag_origin = Some(RowPress { origin: ev.position, item: ei, open_on_release: plain && single && !second, on_release, band });
        // Explorer: a click on the name of the item that was already the only one selected
        // renames it, once the double-click time passes without a second click or a drag
        if plain && !single && ev.click_count == 1 && on_name && was_only && had_focus && !was_renaming {
            self.arm_slow_click(ei, cx);
        }
        cx.notify();
    }

    fn opens_on_single_click(&self, ei: u32, cx: &App) -> bool {
        hand_cursor(cx.global::<crate::settings::Settings>().single_click, self.entries[ei as usize].is_dir())
    }

    fn on_row_mouse_up(&mut self, vi: usize, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(&ei) = self.visible.get(vi) else { return };
        // a press that did not become a drag: what it left for the release (`Release`)
        if let Some(release) = self.drag_origin.as_ref().map(|press| press.on_release) {
            match release {
                Release::Deselect(e) if e == ei => {
                    self.selected.remove(&ei);
                    cx.notify();
                }
                Release::SelectOnly if self.cursor == Some(vi) => {
                    self.select_only(vi);
                    cx.notify();
                }
                _ => {}
            }
        }
        // Open on release so a single-click setting still allows the item to start a drag.
        if self.drag_origin.as_ref().is_some_and(|press| press.open_on_release)
            && !ev.modifiers.control && !ev.modifiers.shift
            && completes_double(self.first_click.as_ref(), self.load_serial, Some(&self.entries[ei as usize].name))
        {
            self.drag_origin = None;
            self.select_only(vi);
            self.open_entry(ei, cx);
        }
    }

    /// Loads supported file metadata after a brief hover and feeds the item hover card popup; a folder is measured once its card opens (`hover_card_opened`).
    fn item_hover(&mut self, vi: usize, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_prefetch_hover(vi, on, cx);
        if !on {
            // by this item's key: when the pointer moved to the next item first, this late leave must not cancel the next one's wait
            match self.visible.get(vi).map(|&ei| (self.path_of(ei), self.entries[ei as usize].name.to_string())) {
                Some((path, name)) => {
                    let key_name = path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or(name);
                    crate::hover_tip::hover_leave((crate::look::window::hwnd_of(window), key_name), cx);
                }
                None => crate::hover_tip::hover(None, cx),
            }
            if let Some(&ei) = self.visible.get(vi)
                && let Some(path) = self.path_of(ei)
                && self.hover_detail_target.as_ref().is_some_and(|(target, _)| target == &path)
            {
                self.hover_detail_target = None;
                self.hover_detail_serial += 1;
                self.stop_hover_walk(&path);
            }
            return;
        }
        let Some(&ei) = self.visible.get(vi) else { return };
        let path = self.path_of(ei);
        let s = cx.global::<crate::settings::Settings>();
        if s.item_hover_details && !crate::fluent_menu::is_open(cx) && !self.native_menu && !self.pointer_away && self.renaming.is_none() {
            let entry = self.entries[ei as usize].clone();
            let folder_size = path.as_ref().filter(|_| entry.is_dir()).and_then(|p| self.hover_size_text(p, cx));
            let media: HoverMedia = path
                .as_ref()
                .and_then(|p| hover_media_kept(&hover_media_cache().lock(), p, (entry.modified_ms, entry.size)))
                .map(|m| (*m).clone())
                .unwrap_or_default();
            let git = self.git_state_of(ei);
            let owner_hwnd = crate::look::window::hwnd_of(window);
            let scale = window.scale_factor();
            let display = window.display(cx).map(|d| d.id());
            let work = window
                .display(cx)
                .map(|d| {
                    let b = d.bounds();
                    rf_win::dock::layout::Rect {
                        left: (f32::from(b.origin.x) * scale).round() as i32,
                        top: (f32::from(b.origin.y) * scale).round() as i32,
                        right: ((f32::from(b.origin.x) + f32::from(b.size.width)) * scale).round() as i32,
                        bottom: ((f32::from(b.origin.y) + f32::from(b.size.height)) * scale).round() as i32,
                    }
                })
                .unwrap_or_else(|| rf_win::dock::layout::Rect { left: 0, top: 0, right: 1920, bottom: 1080 });
            let dark = Palette::for_window(window).dark;
            let key_name = path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| entry.name.to_string());
            let key = (owner_hwnd, key_name);
            // (the card opening starts the measurement: `hover_tip::show_now`)
            let measure = (entry.is_dir() && self.hover_measures(cx)).then(|| cx.entity().downgrade());
            let data = crate::hover_tip::ItemTipData {
                measure,
                entry,
                path: path.clone(),
                folder_size,
                media,
                git,
                dark,
                owner_hwnd,
                scale,
                work,
                display,
            };
            crate::hover_tip::hover(Some((key, data)), cx);
        }
        let Some(path) = path else { return };
        if self.hover_detail_target.as_ref().is_some_and(|(target, _)| target == &path) {
            return;
        }
        self.hover_detail_serial += 1;
        let serial = self.hover_detail_serial;
        if let Some(prev) = self.hover_walk.clone() {
            self.stop_hover_walk(&prev);
        }
        self.hover_detail_target = Some((path.clone(), serial));
        if self.entries[ei as usize].is_dir() {
            return;
        }
        let entry = &self.entries[ei as usize];
        let stamp: HoverStamp = (entry.modified_ms, entry.size);
        if entry.is_cloud_placeholder()
            || !matches!(
                icons::category(entry),
                Category::Image | Category::Video | Category::Audio | Category::Pdf | Category::Document | Category::Spreadsheet
            )
            || hover_media_kept(&hover_media_cache().lock(), &path, stamp).is_some()
        {
            return;
        }
        {
            let mut pending = hover_media_pending().lock();
            if pending.len() >= 4 || !pending.insert(path.clone()) {
                return;
            }
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(160)).await;
            let active = this
                .update(cx, |view, _| view.hover_detail_target.as_ref().is_some_and(|(target, current)| target == &path && *current == serial))
                .unwrap_or(false);
            if !active {
                hover_media_pending().lock().remove(&path);
                return;
            }
            let query_path = path.clone();
            let media = cx.background_spawn(async move { rf_win::props::media_props(&query_path) }).await;
            let media_for_tip = media.clone();
            {
                let mut cache = hover_media_cache().lock();
                if cache.len() >= 512 {
                    cache.clear();
                }
                cache.insert(path.clone(), (stamp, Arc::new(media)));
            }
            hover_media_pending().lock().remove(&path);
            let _ = this.update(cx, |view, cx| {
                crate::hover_tip::update_media(&path, media_for_tip, cx);
                if view.hover_detail_target.as_ref().is_some_and(|(target, current)| target == &path && *current == serial) {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Settings › "Calculate folder sizes on hover": the hover card of the folder at `path` has just opened (the card's own wait is
    /// the only one), so the folder is measured like the folders of the listing are (Everything asked first, then the disk) and the
    /// card's Size line follows the walk (`push_hover_size`). Not on a network drive whose sizes are off (`hover_measures`), nor when
    /// the pointer has moved on since, nor for a size already known or being measured.
    pub(crate) fn hover_card_opened(&mut self, path: &Path, cx: &mut Context<Self>) {
        let on = self.hover_detail_target.as_ref().is_some_and(|(t, _)| t == path);
        if !on || !self.hover_measures(cx) || !hover_wants_size(self.folder_sizes.get(path).copied()) {
            return;
        }
        // folders inside an archive have no size to measure
        if crate::archive_view::is_browsable_path_by_name(path) {
            return;
        }
        self.folder_sizes.remove(path);
        self.hover_walk = Some(path.to_path_buf());
        self.folder_size(path.to_path_buf(), cx);
        cx.notify();
    }

    /// The hover card of `path` is gone (`hover_tip`'s `hide_begin`).
    pub(crate) fn hover_card_closed(&mut self, path: &Path, _cx: &mut Context<Self>) {
        self.stop_hover_walk(path);
    }

    /// Stops the measurement a hover card started for `path`, if it is still running: the walk is cancelled (a batch shared with other
    /// folders runs on, since only a whole batch can be) and the folder goes back to "not measured", so its link works again. A size
    /// that is done stays.
    fn stop_hover_walk(&mut self, path: &Path) {
        if self.hover_walk.as_deref() != Some(path) {
            return;
        }
        self.hover_walk = None;
        if !matches!(self.folder_sizes.get(path), Some(DirSize::Partial(_))) {
            return;
        }
        self.size_queue.retain(|d| d != path);
        let alone = self.size_batches.iter().position(|(_, dirs)| dirs.len() == 1 && dirs[0] == path);
        if let Some(i) = alone {
            self.size_batches.remove(i).0.cancel();
        } else if self.size_batches.iter().any(|(_, dirs)| dirs.iter().any(|d| d == path)) {
            return;
        }
        self.folder_sizes.remove(path);
    }

    /// Settings → "Select on hover": the pointer came onto (or left) the item at `vi`. Like Explorer's "point to select" the item is
    /// selected once the pointer has rested on it for the system's hover time, so passing over items on the way to another one
    /// leaves the selection alone (issue 101: it was in the Details layout only, and at once).
    /// The pointer came onto (or left) a tile of the Grid. In a sliced row (the grouped Grid) it comes onto one slice's copy of the tile
    /// after another: the tile counts as hovered while the pointer is over any of them (`grid_hover`), whatever order the copies are told
    /// in, and "select on hover" hears only the tile's own coming and going.
    fn cell_hover(&mut self, vi: usize, on: bool, sliced: bool, hover_select: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !sliced {
            self.item_hover(vi, on, window, cx);
            if hover_select {
                self.hover_row(vi, on, cx);
            }
            return;
        }
        let before = self.grid_hover.map(|h| h.0);
        self.grid_hover = grid_hover_step(self.grid_hover, vi, on);
        let after = self.grid_hover.map(|h| h.0);
        if before != after {
            if let Some(b) = before {
                self.item_hover(b, false, window, cx);
            }
            if let Some(a) = after {
                self.item_hover(a, true, window, cx);
            }
            if hover_select {
                if let Some(b) = before {
                    self.hover_row(b, false, cx);
                }
                if let Some(a) = after {
                    self.hover_row(a, true, cx);
                }
            }
            cx.notify();
        }
    }

    fn hover_row(&mut self, vi: usize, on: bool, cx: &mut Context<Self>) {
        let Some(&ei) = self.visible.get(vi) else { return };
        if !on {
            if self.hover_pick.is_some_and(|(e, _)| e == ei) {
                self.hover_pick = None;
            }
            return;
        }
        if crate::fluent_menu::is_open(cx) || self.native_menu {
            return;
        }
        self.slow_click_serial += 1;
        let serial = self.slow_click_serial;
        self.hover_pick = Some((ei, serial));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(hover_time()).await;
            let _ = this.update(cx, |v, cx| {
                if v.hover_pick != Some((ei, serial)) {
                    return;
                }
                v.hover_pick = None;
                let Some(now) = v.visible.iter().position(|&e| e == ei) else { return };
                // with Ctrl held the item joins the selection, with Shift the selection runs from the anchor to it, as in Explorer's
                // "point to select" (issue 101: each hover replaced the selection)
                #[cfg(windows)]
                let (ctrl, shift, mouse_down) = unsafe {
                    use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_LBUTTON, VK_RBUTTON, VK_SHIFT};
                    (
                        GetKeyState(VK_CONTROL.0 as i32) < 0,
                        GetKeyState(VK_SHIFT.0 as i32) < 0,
                        GetKeyState(VK_LBUTTON.0 as i32) < 0 || GetKeyState(VK_RBUTTON.0 as i32) < 0,
                    )
                };
                #[cfg(not(windows))]
                let (ctrl, shift, mouse_down) = (false, false, false);
                // not while a press, a drag, a rubber band, a rename, or a context menu is open, and not over an already-selected item
                // inside a multi-selection (issue 603: hovering a selected item to right-click collapsed the selection to that item alone)
                let busy = v.drag_origin.is_some()
                    || v.right_press.is_some()
                    || v.marquee.is_some()
                    || v.renaming.is_some()
                    || v.multi.is_some()
                    || v.native_menu
                    || crate::fluent_menu::is_open(cx)
                    || mouse_down;
                match hover_select_action(v.selected.contains(&ei), busy, ctrl, shift) {
                    HoverSelect::None => {}
                    HoverSelect::Range => {
                        let anchor = v.anchor.unwrap_or(now);
                        v.select_range(anchor, now);
                        v.anchor = Some(anchor);
                        cx.notify();
                    }
                    HoverSelect::Add => {
                        if v.selected.insert(ei) {
                            v.cursor = Some(now);
                            v.anchor = Some(now);
                            cx.notify();
                        }
                    }
                    HoverSelect::SelectOnly => {
                        v.select_only(now);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// A click on an item in a column beside the list's own: that column's folder becomes the list's and the item is selected in it,
    /// at once. WHY (issue 319): a click on a folder there went INTO the folder, where the first item is selected by itself, so
    /// the folder that was clicked looked chosen while Delete took the first item inside it. The columns keep their places
    /// (`column_ancestors`) and the list starts where that column was scrolled to, so the item stays under the pointer.
    fn pick_in_column(&mut self, dir: PathBuf, name: String, is_dir: bool, cx: &mut Context<Self>) {
        self.col_pick = Some(ColPick { target: dir.join(&name), is_dir, at: Instant::now() });
        self.first_click = None;
        self.col_carry = self.col_scrolls.get(&dir).map(|h| h.0.borrow().base_handle.offset().y);
        self.set_reselect(name);
        self.navigate(Location::Path(dir), cx);
    }

    /// The second click of a double click whose first one picked an item in another column (`pick_in_column`): it opens that item,
    /// a folder in the list and a file with its program, whatever stands under the pointer by now (the listing is a new one, so
    /// the list itself does not take the pair for a double click). `false`: no such pick was waiting.
    fn finish_col_pick(&mut self, cx: &mut Context<Self>) -> bool {
        #[cfg(windows)]
        let wait = std::time::Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64);
        #[cfg(not(windows))]
        let wait = std::time::Duration::from_millis(500);
        let Some(pick) = self.col_pick.take().filter(|p| p.at.elapsed() <= wait) else { return false };
        if pick.is_dir {
            self.clear_reselect();
            self.col_carry = None;
            self.navigate(Location::Path(pick.target), cx);
        } else if !is_lnk(&pick.target) {
            // The first click made this column current. Photos needs its order just as in the main list (issue 2098).
            open_in_background_sorted(pick.target, self.sort.key, self.sort.dir == SortDir::Asc, cx);
        } else {
            // (a shortcut to a folder opens that folder here, as in the list: a user on Discord, 2026-11-20)
            let view = cx.entity();
            open_file_or_link(pick.target, cx, move |dir, cx| view.update(cx, |v, cx| v.navigate(Location::Path(dir), cx)));
        }
        true
    }

    /// A click on a row of a column beside the list's own (`second`: the second of a double click).
    fn column_row_click(&mut self, dir: PathBuf, name: String, is_dir: bool, second: bool, ctrl: bool, cx: &mut Context<Self>) {
        // Ctrl+double-click on a folder opens a new tab (discussion 3256), as the column's middle click does: always in front
        if second && ctrl && is_dir {
            self.col_pick = None;
            cx.emit(FolderEvent::OpenInNewTab(Location::Path(dir.join(name))));
        } else if second {
            self.finish_col_pick(cx);
        } else if hand_cursor(cx.global::<crate::settings::Settings>().single_click, is_dir) {
            // Settings → "Open items with a single click": a folder opens, as it does in the list
            self.col_pick = None;
            self.navigate(Location::Path(dir.join(name)), cx);
        } else {
            self.pick_in_column(dir, name, is_dir, cx);
        }
    }

    /// A press on the empty space of a column beside the list's own. A single click activates that column's folder immediately
    /// without auto-selecting its first item (issue 857), keeping its scroll position and without letting the press fall through
    /// to clear the previous column's selection (issue 140); a double click there goes up, as one in the list's own column does
    /// (Settings → "Double-click an empty area to go up"; issue 318).
    fn column_empty_press(&mut self, dir: PathBuf, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let second = is_second_click(ev.click_count);
        let double = second && completes_double(self.first_click.as_ref(), self.load_serial, None);
        self.first_click = (!second).then(|| FirstClick { load: self.load_serial, name: None });
        if !second {
            self.col_pick = None;
            self.clear_reselect();
            self.place_back = self.col_scrolls.get(&dir).map(|h| (dir.clone(), h.0.borrow().base_handle.offset().y));
            self.col_no_autoselect = Some(dir.clone());
            self.navigate(Location::Path(dir), cx);
        } else if !double {
            self.finish_col_pick(cx);
        } else if cx.global::<crate::settings::Settings>().double_click_up && !(ev.modifiers.control && cx.global::<crate::settings::Settings>().ctrl_double_new_tab) {
            self.up(cx);
        }
    }

    fn arm_slow_click(&mut self, ei: u32, cx: &mut Context<Self>) {
        self.slow_click_serial += 1;
        let serial = self.slow_click_serial;
        self.slow_click = Some((ei, serial));
        #[cfg(windows)]
        let wait = std::time::Duration::from_millis(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime() } as u64);
        #[cfg(not(windows))]
        let wait = std::time::Duration::from_millis(500);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let _ = this.update(cx, |v, cx| {
                if v.slow_click != Some((ei, serial)) {
                    return;
                }
                v.slow_click = None;
                // the selection must still be just this item, under the cursor
                let still = v.selected.len() == 1 && v.selected.contains(&ei) && v.cursor_entry() == Some(ei);
                if still && v.renaming.is_none() {
                    v.request_rename();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The text of one of a row's cells other than its name (a date, the type, the size…), as wide as the text itself: a press on it
    /// takes hold of the item, as a press on its name does, and a press on the empty rest of the cell starts a selection box (see
    /// `row_press_band`). An empty text takes no room, so it holds nothing.
    pub(crate) fn held_text(text: impl Into<SharedString>, cx: &Context<Self>) -> Div {
        div()
            .min_w_0()
            .flex_shrink(1.)
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.text_hit = true))
            .child(text.into())
    }

    fn on_drag_motion(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = &self.drag_origin else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            // (issue 1067, a drag that does not start: a press given up here while the button is really down is one way to lose it)
            if rf_win::keys::left_button_down() {
                log::warn!("drag: a press on an item was given up: a mouse move came without the left button ({:?}) while the button is down", ev.pressed_button);
            }
            self.drag_origin = None;
            return;
        }
        let d = ev.position - press.origin;
        if let Some(add) = press.band.filter(|_| d.x.abs() + d.y.abs() > px(4.)) {
            if !can_marquee(self.error.is_some(), self.visible.len()) {
                self.drag_origin = None;
                return;
            }
            let start = self.content_point(press.origin);
            let base = if add { self.selected.clone() } else { HashSet::new() };
            let toggle = add && ev.modifiers.control && !ev.modifiers.shift;
            self.drag_origin = None;
            self.slow_click = None;
            self.hover_pick = None;
            self.marquee = Some(Marquee { start, cur: start, base, toggle });
            self.update_marquee(ev.position, cx);
            return;
        }
        if d.x.abs() + d.y.abs() > px(8.) {
            let grabbed = press.item;
            self.drag_origin = None;
            self.slow_click = None;
            self.hover_pick = None;
            self.start_drag_out(grabbed, window, cx);
        }
    }

    /// Window position → coordinates inside the scrolled list content.
    fn content_point(&self, pos: Point<Pixels>) -> Point<Pixels> {
        let st = self.scroll.0.borrow();
        let b = st.base_handle.bounds();
        let off = st.base_handle.offset();
        point(pos.x - b.origin.x - off.x, pos.y - b.origin.y - off.y)
    }

    fn begin_marquee(&mut self, ev: &MouseDownEvent) {
        if !can_marquee(self.error.is_some(), self.visible.len()) {
            return;
        }
        let p = self.content_point(ev.position);
        let base = if ev.modifiers.control || ev.modifiers.shift { self.selected.clone() } else { HashSet::new() };
        let toggle = ev.modifiers.control && !ev.modifiers.shift;
        self.marquee = Some(Marquee { start: p, cur: p, base, toggle });
    }

    /// The pointer moved while a selection box is being drawn, wherever it is now: over the list, over another part of the window
    /// or outside the window. The box reaches to the nearest point of the list's `area`, and past its top or bottom edge the list
    /// scrolls, as in Explorer. WHY (issue 309): the list heard the pointer only while it was over the list, so the box stood
    /// still as soon as the pointer left it, towards the sidebar or out of the window.
    fn marquee_moved(&mut self, pos: Point<Pixels>, area: Bounds<Pixels>, cx: &mut Context<Self>) {
        let (l, t) = (f32::from(area.origin.x), f32::from(area.origin.y));
        let (r, b) = (l + f32::from(area.size.width), t + f32::from(area.size.height));
        let ((x, y), over) = marquee_reach((f32::from(pos.x), f32::from(pos.y)), (l, t, r, b));
        self.marquee_at = point(px(x), px(y));
        self.marquee_over = over;
        self.update_marquee(self.marquee_at, cx);
        if over != 0. && !self.marquee_scrolling {
            self.marquee_scrolling = true;
            const STEP: std::time::Duration = std::time::Duration::from_millis(16);
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(STEP).await;
                    if !this.update(cx, |v, cx| v.marquee_scroll_step(STEP.as_secs_f32(), cx)).unwrap_or(false) {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    /// One step of the scroll under a selection box whose pointer is past the list's top or bottom edge. `false`: it is over.
    fn marquee_scroll_step(&mut self, secs: f32, cx: &mut Context<Self>) -> bool {
        if self.marquee.is_none() || self.marquee_over == 0. {
            self.marquee_scrolling = false;
            return false;
        }
        let base = self.scroll.0.borrow().base_handle.clone();
        let mut o = base.offset();
        let y = (o.y - px(marquee_scroll_speed(self.marquee_over) * secs)).clamp(-base.max_offset().y, px(0.));
        if y != o.y {
            o.y = y;
            base.set_offset(o);
            self.update_marquee(self.marquee_at, cx);
        }
        true
    }

    fn update_marquee(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let cur = self.content_point(pos);
        let Some(m) = self.marquee.as_mut() else { return };
        m.cur = cur;
        let (x0, x1) = (f32::from(m.start.x.min(cur.x)), f32::from(m.start.x.max(cur.x)));
        let (y0, y1) = (f32::from(m.start.y.min(cur.y)), f32::from(m.start.y.max(cur.y)));
        // (the items under the box; `marquee_selection` puts them together with the selection the box started from)
        let mut sel = HashSet::new();
        let n = self.visible.len();
        if n > 0 && (y1 - y0 > 2.0 || x1 - x0 > 2.0) {
            match self.view_mode {
                ViewMode::Details => {
                    let pad = 4.0;
                    let names_only = cx.global::<crate::settings::Settings>().details_name_only;
                    let area = Bounds::from_corners(point(px(x0), px(y0)), point(px(x1), px(y1)));
                    let rows = if self.grouped() { self.rows.len() } else { n };
                    // the list's own pitch: it puts row i at i x its height in WHOLE device pixels, so at 175 % a 30 px row is 29.71 px
                    // apart and 30 drifted by 0.29 px a row, two rows off by row 100 (issue 807)
                    let h = self
                        .scroll
                        .0
                        .borrow()
                        .last_item_size
                        .map(|s| f32::from(s.contents.height) / rows.max(1) as f32)
                        .filter(|h| *h > 1.0)
                        .unwrap_or_else(|| f32::from(self.row_h()));
                    if y1 >= pad {
                        let first = ((y0 - pad).max(0.0) / h) as usize;
                        let last = (((y1 - pad) / h) as usize).min(rows - 1);
                        for r in first..=last.max(first).min(rows - 1) {
                            let vi = if self.grouped() {
                                match self.rows[r] {
                                    Row::Item(vi) => vi,
                                    Row::Header(..) => continue,
                                }
                            } else {
                                r
                            };
                            if let Some(&ei) = self.visible.get(vi) {
                                if !names_only || self.name_targets.get(&ei).is_some_and(|t| t.touches(area)) {
                                    sel.insert(ei);
                                }
                            }
                        }
                    }
                }
                ViewMode::Columns => {
                    // the current column's rows (28 px under 4 px of padding), while the band touches that column (issue 263: it
                    // was drawn over the first column and selected nothing)
                    let (pad, h) = (4.0, 28.0);
                    if y1 >= pad && x1 >= 0.0 && x0 <= f32::from(COL_W) {
                        let first = ((y0 - pad).max(0.0) / h) as usize;
                        let last = (((y1 - pad) / h) as usize).min(n - 1);
                        for vi in first..=last.max(first).min(n - 1) {
                            sel.insert(self.visible[vi]);
                        }
                    }
                }
                ViewMode::Grid => {
                    let (pt, pl) = (8.0, 6.0);
                    let cw = f32::from(self.grid_tile_w() + GRID_GAP);
                    let rh = f32::from(self.grid_row_h());
                    let cols = self.grid_cols.max(1);
                    // the list's own pitch for its lines, as Details takes it (issue 5105)
                    let contents_h = self.scroll.0.borrow().last_item_size.map(|s| f32::from(s.contents.height));
                    if self.list_rows > 0 {
                        // the List filled column by column: the rows and the columns the band touches
                        let rows = self.list_rows;
                        let rh = marquee_pitch(contents_h, rows, rh);
                        let (pt, pl) = (LIST_PAD_TOP, LIST_PAD_LEFT);
                        if y1 >= pt && x1 >= pl {
                            let r0 = ((y0 - pt).max(0.0) / rh) as usize;
                            let r1 = (((y1 - pt) / rh) as usize).min(rows - 1);
                            let (c0, c1) = (self.list_col_at(x0), self.list_col_at(x1));
                            for c in c0..=c1 {
                                for r in r0..=r1.max(r0) {
                                    if let Some(&ei) = self.visible.get(c * rows + r) {
                                        sel.insert(ei);
                                    }
                                }
                            }
                        }
                    } else if self.photos() && y1 >= pt && x1 >= pl {
                        // the pictures and tiles the band touches, from the Photos layout's own rows
                        let layout = self.photo_layout_now();
                        for vi in layout.hit((y0 - pt).max(0.)..(y1 - pt), (x0 - pl).max(0.)..(x1 - pl)) {
                            if let Some(&ei) = self.visible.get(vi) {
                                sel.insert(ei);
                            }
                        }
                    } else if self.grid_grouped() && y1 >= pt && x1 >= pl {
                        // lines one slice high: every row of tiles a slice of the band touches
                        let units = self.grid_units_now();
                        let unit = marquee_pitch(contents_h, units.0.len(), f32::from(self.grid_slices().1));
                        let u0 = ((y0 - pt).max(0.0) / unit) as usize;
                        let u1 = (((y1 - pt) / unit) as usize).min(units.0.len().saturating_sub(1));
                        let c0 = ((x0 - pl).max(0.0) / cw) as usize;
                        let c1 = (((x1 - pl) / cw) as usize).min(cols - 1);
                        for u in u0..=u1 {
                            if let Some(GridUnit::Tiles { start, len, .. }) = units.0.get(u) {
                                for c in c0..=c1.min(len - 1) {
                                    if let Some(&ei) = self.visible.get(start + c) {
                                        sel.insert(ei);
                                    }
                                }
                            }
                        }
                    } else if y1 >= pt && x1 >= pl {
                        let rh = marquee_pitch(contents_h, n.div_ceil(cols), rh);
                        let r0 = ((y0 - pt).max(0.0) / rh) as usize;
                        let r1 = ((y1 - pt) / rh) as usize;
                        let c0 = ((x0 - pl).max(0.0) / cw) as usize;
                        let c1 = (((x1 - pl) / cw) as usize).min(cols - 1);
                        for r in r0..=r1 {
                            for c in c0..=c1 {
                                let vi = r * cols + c;
                                if vi < n {
                                    sel.insert(self.visible[vi]);
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(m) = self.marquee.as_ref() {
            self.selected = marquee_selection(&m.base, sel, m.toggle);
        }
        self.focus_walk = false;
        cx.notify();
    }

    fn render_marquee(&self, p: &Palette) -> Option<AnyElement> {
        let m = self.marquee.as_ref()?;
        let (off, list_origin) = {
            let st = self.scroll.0.borrow();
            (st.base_handle.offset(), st.base_handle.bounds().origin)
        };
        // the Column view's list is the current column, right of the others: the band is drawn where that column is (issue 263); over
        // the ".." row the list's rows begin that much lower
        let shift = if self.view_mode == ViewMode::Columns { list_origin - self.content_origin } else { point(px(0.), self.parent_row_h) };
        let x0 = m.start.x.min(m.cur.x) + off.x + shift.x;
        let y0 = m.start.y.min(m.cur.y) + off.y + shift.y;
        let w = (m.start.x - m.cur.x).abs();
        let h = (m.start.y - m.cur.y).abs();
        if w < px(3.) && h < px(3.) {
            return None;
        }
        // (cut at the list's edges: a box whose start has scrolled out of view was drawn on over the toolbar)
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .overflow_hidden()
                .child(div().absolute().left(x0).top(y0).w(w).h(h).bg(p.selection).border_1().border_color(p.selection_border))
                .into_any_element(),
        )
    }

    /// The ".." row of Total Commander (Settings → `parent_row`, off by default): the folder above, over the list's items and outside
    /// their order, so it stays first whatever the sort. It is no item: Select All, the item count, a drag, a copy and the item menus
    /// never see it. A double click on it (one click with "open with a single click"), or Enter while the keyboard is on it, is Up.
    /// `None` where it is not shown; sets `parent_row_h` for the selection box either way.
    fn render_parent_row(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.has_parent_row(cx) {
            self.parent_row_h = px(0.);
            return None;
        }
        let h = if self.view_mode == ViewMode::Details { self.row_h() } else { px(28.) };
        self.parent_row_h = h;
        let focused = self.parent_row_focused(cx);
        Some(
            h_flex()
                .id("parent-row")
                .flex_shrink_0()
                .h(h)
                .mx(px(6.))
                .px(px(4.))
                .gap_2()
                .items_center()
                .rounded(theme::RADIUS_SM)
                .text_size(crate::settings::list_text_px(window))
                .text_color(p.text)
                .cursor_pointer()
                .aria_label("..")
                .when(focused, |d| d.bg(p.selection).border_1().border_color(p.selection_border))
                .when(!focused, |d| d.hover(|s| s.bg(p.hover)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        // (the list's own press would clear the selection and start a selection box)
                        cx.stop_propagation();
                        window.focus(&this.focus, cx);
                        this.commit_rename_if_open(window, cx);
                        let second = is_second_click(ev.click_count);
                        let double = second && completes_double(this.first_click.as_ref(), this.load_serial, Some(".."));
                        this.first_click = (!second).then(|| FirstClick { load: this.load_serial, name: Some(Arc::from("..")) });
                        // (".." is a folder: "open with a single click" for folders opens it with one click, as it opens them)
                        if double || (!second && hand_cursor(cx.global::<crate::settings::Settings>().single_click, true)) {
                            this.up(cx);
                        } else {
                            this.focus_parent_row(cx);
                        }
                    }),
                )
                // (no item menu: the row is no file; nor the folder's own menu, which a right click on the list's empty space opens)
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .child(Icon::new(L::FolderUp).size(px(16.)).text_color(p.accent).flex_shrink_0())
                .child("..")
                .into_any_element(),
        )
    }

    /// Space held to peek (QuickLook's "hold to preview"): released after a long press, the
    /// preview it opened closes. A short press keeps toggling as before.
    fn on_key_up(&mut self, ev: &KeyUpEvent, cx: &mut Context<Self>) {
        if ev.keystroke.key != "space" {
            return;
        }
        let Some(pressed) = self.space_hold.take() else { return };
        if pressed.elapsed() >= std::time::Duration::from_millis(400)
            && QUICK_LOOK_OPEN.load(Ordering::Relaxed)
            && crate::look::config::LookSettings::load().look_hold_to_close
        {
            cx.emit(FolderEvent::QuickLook);
        }
    }

    /// Explorer-style type-ahead: typing selects the next item whose name starts with the typed text.
    fn on_typeahead(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        // Ctrl+Alt together is AltGr on Windows (Turkish Q: AltGr+ı = i, AltGr+Q = @): that is text
        let altgr = m.control && m.alt;
        // Ctrl+arrows walk the focus without touching the selection (the Explorer way); Ctrl+Space is ToggleSelection's.
        if self.view_mode != ViewMode::Columns && m.control && !m.alt && !m.platform && self.renaming.is_none() {
            let delta = match ev.keystroke.key.as_str() {
                "down" => Some(self.row_step()),
                "up" => Some(-self.row_step()),
                "left" if self.view_mode == ViewMode::Grid => Some(-self.side_step()),
                "right" if self.view_mode == ViewMode::Grid => Some(self.side_step()),
                "home" => Some(isize::MIN / 2),
                "end" => Some(isize::MAX / 2),
                "pagedown" => Some(PAGE_STEP),
                "pageup" => Some(-PAGE_STEP),
                _ => None,
            };
            if let Some(delta) = delta {
                self.key_move_with(delta, true, cx);
                cx.stop_propagation();
                return;
            }
        }
        if ((m.control || m.alt) && !altgr) || m.platform || self.renaming.is_some() {
            return;
        }
        let now = Instant::now();
        // Settings → "tc_keys", Total Commander's keys: Space marks or unmarks the item under the cursor (it stays), * marks all or
        // none, F3 is the preview (Space's, upstream). The list has the keyboard here, so a text box never gets these; a name being
        // typed ahead keeps its Space.
        let tc_list = self.tc_on && !matches!(self.location(), Location::Home | Location::Settings | Location::DiskUsage(_) | Location::Downloads | Location::WhatsNew);
        if tc_list && self.renaming.is_none() && !m.control && !m.alt && !m.platform {
            let typing = !self.typeahead.0.is_empty() && now.duration_since(self.typeahead.1) <= std::time::Duration::from_millis(900);
            let star = ev.keystroke.key_char.as_deref() == Some("*");
            if !typing && (star || (ev.keystroke.key == "space" && !m.shift) || (ev.keystroke.key == "f3" && !m.shift)) {
                // (holding the key repeats it: one action per press)
                let done = ev.is_held
                    || if star {
                        self.tc_mark_all(cx)
                    } else if ev.keystroke.key == "space" {
                        self.tc_space(cx)
                    } else {
                        self.tc_preview(cx)
                    };
                if done {
                    cx.stop_propagation();
                    return;
                }
            }
        }
        // Space: Quick Look — unless a type-ahead name is being typed ("my file")
        if ev.keystroke.key == "space" && !m.shift && !tc_list {
            let typing = !self.typeahead.0.is_empty() && now.duration_since(self.typeahead.1) <= std::time::Duration::from_millis(900);
            if !typing {
                // holding Space repeats the key: one toggle per press
                if ev.is_held {
                    cx.stop_propagation();
                    return;
                }
                // Home keeps its selection in home_selected and has no folder cursor (issue 3024): ask what the preview would show instead.
                if self.preview_target().is_some() || QUICK_LOOK_OPEN.load(Ordering::Relaxed) {
                    self.space_hold = (!QUICK_LOOK_OPEN.load(Ordering::Relaxed)).then_some(now);
                    cx.emit(FolderEvent::QuickLook);
                    cx.stop_propagation();
                }
                return;
            }
        }
        let Some(ch) = ev.keystroke.key_char.as_ref().filter(|c| !c.chars().any(|c| c.is_control())) else { return };
        // Settings → "Typing in a folder": the letters go to the search box (File Pilot's way, Discord 2026-11-30) or to the filter bar
        // (OneCommander's way, issue 106) instead of selecting the item they begin
        let (to_search, to_filter) = {
            let s = cx.global::<crate::settings::Settings>();
            (s.type_to_search, s.type_to_filter)
        };
        let in_shell = matches!(self.location(), Location::Shell { .. });
        if !ch.is_empty()
            && let Some(search) = typing_starts_search(to_search, to_filter, self.location().path().is_some(), in_shell, self.picking)
        {
            cx.emit(if search { FolderEvent::StartSearch(ch.clone()) } else { FolderEvent::StartFilter(ch.clone()) });
            cx.stop_propagation();
            return;
        }
        // Home has no rows of its own (`visible` is what the folder before left): its tiles are searched by name instead
        if matches!(self.location(), Location::Home) {
            if !ch.is_empty() && self.home_typeahead(ch, now, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if ch.is_empty() || self.visible.is_empty() {
            return;
        }
        let fresh = now.duration_since(self.typeahead.1) > std::time::Duration::from_millis(900);
        if fresh {
            self.typeahead.0.clear();
        }
        self.typeahead.0.push_str(&rf_core::entry::fold_case(ch));
        self.typeahead.1 = now;
        let needle = self.typeahead.0.clone();
        // Repeating one letter cycles through matches; otherwise search from the cursor.
        let single_repeat = needle.chars().count() > 1 && needle.chars().all(|c| Some(c) == needle.chars().next());
        let needle = if single_repeat { needle.chars().next().unwrap().to_string() } else { needle };
        let n = self.visible.len();
        let start = match self.cursor {
            Some(c) if fresh || single_repeat => c + 1,
            Some(c) => c,
            None => 0,
        };
        for k in 0..n {
            let vi = (start + k) % n;
            let name = rf_core::entry::fold_case(self.entries[self.visible[vi] as usize].shown());
            if name.starts_with(&needle) {
                self.select_only(vi);
                self.reveal_item(vi);
                cx.notify();
                cx.stop_propagation();
                return;
            }
        }
    }

    pub fn selection_paths(&self) -> Vec<PathBuf> {
        // Checked recent items on Home count as the selection regardless of `home_recent_own_menu`
        // so commands like copy act on the whole checked group.
        if matches!(self.location(), Location::Home) && !self.recent_selected.is_empty() {
            return sorted_recent_paths(&self.recent_selected);
        }
        if let Some(p) = self.home_target() {
            return vec![p];
        }
        self.acted_on().into_iter().filter_map(|i| self.path_of(i)).collect()
    }

    /// What F5, F6 and "to the other pane" copy or move: the selection's paths, or in a shell folder (a phone) the items' parsing
    /// names, which Windows' engine takes (such items have no file-system path).
    pub fn transfer_sources(&self) -> Vec<PathBuf> {
        if matches!(self.location(), Location::Shell { .. }) {
            return self
                .acted_on()
                .into_iter()
                .filter_map(|i| self.shell_items.get(i as usize))
                .map(|c| c.fs_path.clone().unwrap_or_else(|| PathBuf::from(&c.parsing)))
                .collect();
        }
        self.selection_paths()
    }

    /// The marked items' paths only (what the script interface tells: no item under the cursor stands in for them).
    pub fn marked_paths(&self) -> Vec<PathBuf> {
        let mut v: Vec<u32> = self.selected.iter().copied().collect();
        v.sort_unstable();
        v.into_iter().filter_map(|i| self.path_of(i)).collect()
    }

    /// The path of the item under the cursor, when there is one.
    pub fn cursor_path(&self) -> Option<PathBuf> {
        self.cursor.and_then(|c| self.visible.get(c)).and_then(|&ei| self.path_of(ei))
    }

    /// The selection, each with whether it is a folder (no disk access).
    pub fn selection_with_kind(&self) -> Vec<(PathBuf, bool)> {
        self.acted_on().into_iter().filter_map(|i| self.path_of(i).map(|p| (p, self.entries[i as usize].is_dir()))).collect()
    }

    /// Selection as the Open/Attach picker sees it: on Home, checked recent items (with their
    /// cached kind) take precedence when present so users can attach them directly.
    pub fn picker_selection_with_kind(&self, cx: &App) -> Vec<(PathBuf, bool)> {
        if matches!(self.location(), Location::Home) && !self.recent_selected.is_empty() {
            let items = recent_items_with_kind(&self.places.read(cx).recent, &self.recent_selected);
            if !items.is_empty() {
                return items;
            }
        }
        self.selection_with_kind()
    }

    /// Home has no listing. Its selection is a recent item or a folder tile (issue 1737).
    pub(crate) fn name_selection(&self, cx: &App) -> Vec<(PathBuf, bool)> {
        if matches!(self.location(), Location::Home) {
            let Some(path) = self.home_selected.clone() else { return Vec::new() };
            let recent = self.places.read(cx).recent.iter().find(|r| r.target == path);
            return vec![(path, recent.is_none_or(|r| r.is_dir))];
        }
        self.selection_with_kind()
    }

    /// [`Self::selection_with_kind`] in the order the list shows the items, the upper one first (only what is shown: an item a
    /// filter hides is left out).
    pub fn selection_shown_with_kind(&self) -> Vec<(PathBuf, bool)> {
        self.visible.iter().filter(|ei| self.selected.contains(ei)).filter_map(|&ei| self.path_of(ei).map(|p| (p, self.entries[ei as usize].is_dir()))).collect()
    }

    pub fn item_count(&self) -> usize {
        self.visible.len()
    }

    pub fn selection_summary(&self) -> (usize, u64, bool) {
        let mut size = 0;
        let mut has_dir = false;
        for &i in &self.selected {
            let e = &self.entries[i as usize];
            size += e.size;
            has_dir |= e.is_dir();
        }
        (self.selected.len(), size, has_dir)
    }

    /// Folders whose size was measured carry it in their entry, so sorting by Size puts them
    /// among the files by their real size. Returns whether anything changed.
    fn apply_dir_sizes(&mut self, on_disk: bool) -> bool {
        if self.folder_sizes.is_empty() {
            return false;
        }
        let mut changed = false;
        for i in 0..self.entries.len() {
            if !self.entries[i].is_dir() {
                continue;
            }
            let Some(p) = self.path_of(i as u32) else { continue };
            if let Some(DirSize::Done(s)) = self.folder_sizes.get(&p) {
                let b = DirSize::bytes(*s, on_disk);
                if self.entries[i].size != b {
                    self.entries[i].size = b;
                    self.entries_gen += 1;
                    changed = true;
                }
            }
        }
        changed
    }

    /// Re-sorts when measured folder sizes changed what a Size sort shows.
    fn resort_for_sizes(&mut self, cx: &App) {
        let on_disk = cx.global::<crate::settings::Settings>().folder_size_on_disk;
        // (chosen before the new sizes go in: a row whose size changes now is about to move, see `size_resort_anchor`)
        let anchor = (self.sort.key == SortKey::Size).then(|| self.size_resort_anchor(on_disk)).flatten();
        if self.apply_dir_sizes(on_disk) && self.sort.key == SortKey::Size {
            // the row one is looking at stays where it is on the screen while the measured sizes move the others around (a user on
            // Discord, 2026-12-05: after Back in a big folder sorted by size the list stood "at a different area": the place was put
            // back in pixels, then the sizes that arrived after it reordered the rows under it)
            let cursor_ei = self.cursor.and_then(|c| self.visible.get(c).copied());
            self.rebuild_visible();
            if let Some(ei) = cursor_ei {
                self.cursor = self.visible.iter().position(|&i| i == ei);
            }
            if let Some((ei, from_top)) = anchor {
                self.put_row_at(ei, from_top);
            }
        }
    }

    /// The row a Size re-sort keeps in place: the selected one when it is on the screen, else the first row whose top is on it, as
    /// (entry, its top minus the list's scrolled top). None at the very top of the list (there the biggest folder is to come up to the
    /// top, issue 283) and outside the plain Details layout (other layouts and groups place their rows another way).
    fn size_resort_anchor(&self, on_disk: bool) -> Option<(u32, Pixels)> {
        if self.view_mode != ViewMode::Details || self.grouped() {
            return None;
        }
        let (y, h) = {
            let st = self.scroll.0.borrow();
            (-st.base_handle.offset().y, st.base_handle.bounds().size.height)
        };
        if y <= px(0.5) {
            return None;
        }
        let rh = self.row_h();
        let first = (y / rh).ceil() as usize;
        let last = ((y + h) / rh).floor() as usize;
        // without a selected row on the screen, the first row that will not move itself: a file, or a folder whose measured size is
        // the one it is sorted by already. A folder whose size comes now jumps to its place, and the list went with it (Discord: Back
        // with "Select the previous folder when going up" off landed at the top, the anchor was WinSxS as its 19 GB came in).
        let settled = |vi: usize| {
            self.visible.get(vi).is_some_and(|&ei| {
                let e = &self.entries[ei as usize];
                !e.is_dir()
                    || self
                        .path_of(ei)
                        .is_some_and(|p| matches!(self.folder_sizes.get(&p), Some(DirSize::Done(s)) if DirSize::bytes(*s, on_disk) == e.size))
            })
        };
        let vi = self
            .cursor
            .filter(|&c| c >= first && c < last && self.visible.get(c).is_some_and(|ei| self.selected.contains(ei)))
            .or_else(|| {
                let name = self.back_row.as_deref()?;
                (first..last.min(self.visible.len())).find(|&vi| *self.entries[self.visible[vi] as usize].name == *name)
            })
            .or_else(|| (first..last.min(self.visible.len())).find(|&vi| settled(vi)))
            .unwrap_or(first);
        let ei = *self.visible.get(vi)?;
        Some((ei, rh * vi as f32 - y))
    }

    /// Scrolls the Details list so that entry `ei`'s row stands `from_top` below the list's top (see `size_resort_anchor`).
    fn put_row_at(&mut self, ei: u32, from_top: Pixels) {
        let Some(vi) = self.visible.iter().position(|&i| i == ei) else { return };
        let y = (self.row_h() * vi as f32 - from_top).max(px(0.));
        let base = self.scroll.0.borrow().base_handle.clone();
        let mut o = base.offset();
        o.y = -y;
        base.set_offset(o);
    }

    /// Narrow panes (dual pane, small windows) drop columns: Type first, then Date.
    /// Size of folder `p` as far as known; asks for it when it was never requested. Requests of
    /// one frame start together as one batch (all folders walk in parallel, each shows up as soon
    /// as it is done; running totals in between).
    fn folder_size(&mut self, p: PathBuf, cx: &mut Context<Self>) -> DirSize {
        if let Some(v) = self.folder_sizes.get(&p) {
            return *v;
        }
        self.folder_sizes.insert(p.clone(), DirSize::Partial(0));
        if self.size_queue.is_empty() {
            let this = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = this.update(cx, |v, cx| v.start_size_batch(cx));
            });
        }
        self.size_queue.push(p);
        DirSize::Partial(0)
    }

    /// Sorted by Size with folder sizes on: every folder of the listing is measured, not only those on the screen, so the biggest
    /// one comes to the top without scrolling down to it first (issue 283: "Largest folder is somewhere on the list, but not on top").
    fn measure_all_for_size_sort(&mut self, cx: &mut Context<Self>) {
        if self.sort.key != SortKey::Size || !(self.folder_sizes_here(cx) || cx.global::<crate::settings::Settings>().folder_sizes_everything) {
            return;
        }
        if self.location().path().is_some_and(crate::archive_view::is_browsable_path) {
            return;
        }
        let dirs: Vec<PathBuf> = (0..self.entries.len()).filter(|&i| self.entries[i].is_dir()).filter_map(|i| self.path_of(i as u32)).collect();
        for d in dirs {
            self.folder_size(d, cx);
        }
    }

    /// Whether folder sizes are measured in this listing: the setting, and on a network drive the setting for those too. Whether the
    /// place is on the network is asked once per place (`net_place`).
    pub(crate) fn folder_sizes_here(&self, cx: &App) -> bool {
        cx.global::<crate::settings::Settings>().calculate_folder_sizes && self.sizes_allowed_on_this_place(cx)
    }

    /// The network half of `folder_sizes_here`: false on a network drive with "folder sizes on network" off.
    fn sizes_allowed_on_this_place(&self, cx: &App) -> bool {
        let s = cx.global::<crate::settings::Settings>();
        if s.folder_sizes_on_network {
            return true;
        }
        let Some(dir) = self.location().path() else { return true };
        let mut memo = self.net_place.borrow_mut();
        match &*memo {
            Some((d, net)) if d.as_path() == dir => !*net,
            _ => {
                let net = rf_win::drives::is_network_path(dir);
                *memo = Some((dir.to_path_buf(), net));
                !net
            }
        }
    }

    /// Whether a folder's hover card measures the folder: the setting (its own opt-in, so "Calculate folder sizes", which measures
    /// every folder of the listing, may stay off), and the place allowing sizes (a network drive only with its switch on). Without
    /// this the card must not promise a size ("Calculating size…" for ever).
    fn hover_measures(&self, cx: &App) -> bool {
        cx.global::<crate::settings::Settings>().folder_size_on_hover && self.sizes_allowed_on_this_place(cx)
    }

    /// The size line of a folder's hover card now (`tip_size_text`).
    fn hover_size_text(&self, path: &Path, cx: &App) -> Option<String> {
        let s = cx.global::<crate::settings::Settings>();
        tip_size_text(self.folder_sizes.get(path).copied(), s.folder_size_on_disk, self.hover_measures(cx))
    }

    /// The folder under the pointer got a new size (the walk's running total, or its end): the open hover card shows it.
    fn push_hover_size(&self, cx: &mut Context<Self>) {
        if !self.hover_measures(cx) {
            return;
        }
        let Some((path, _)) = self.hover_detail_target.clone() else { return };
        if !self.folder_sizes.contains_key(&path) {
            return;
        }
        let text = self.hover_size_text(&path, cx);
        crate::hover_tip::update_folder_size(&path, text, cx);
    }

    /// The "Calculate size" link of a folder: the disk is walked, whatever Everything said, network drives included.
    fn measure_by_hand(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.size_walk_only.insert(dir.clone());
        self.folder_sizes.remove(&dir);
        self.folder_size(dir, cx);
        cx.notify();
    }

    fn start_size_batch(&mut self, cx: &mut Context<Self>) {
        let dirs = std::mem::take(&mut self.size_queue);
        if dirs.is_empty() {
            return;
        }
        // Settings › "Folder sizes from Everything": its index is asked first (one query per parent folder, a few milliseconds);
        // what it does not know is walked only with "Calculate folder sizes" on, or when asked for by hand (walked as that setting
        // says, network drives included or not)
        let (everything, walk_unknown) = (cx.global::<crate::settings::Settings>().folder_sizes_everything, self.folder_sizes_here(cx));
        if !everything {
            self.walk_sizes(dirs, cx);
            return;
        }
        let (walk, ask): (Vec<PathBuf>, Vec<PathBuf>) = dirs.into_iter().partition(|d| self.size_walk_only.contains(d));
        if !walk.is_empty() {
            self.walk_sizes(walk, cx);
        }
        if ask.is_empty() {
            return;
        }
        let task = cx.background_executor().spawn(async move {
            let sizes = rf_win::everything::folder_sizes(&ask);
            (ask, sizes)
        });
        cx.spawn(async move |this, cx| {
            let (ask, sizes) = task.await;
            let _ = this.update(cx, |v, cx| {
                let mut unknown = Vec::new();
                for d in ask {
                    // (a folder no longer waiting for its size, the listing having changed meanwhile, is left alone)
                    if !matches!(v.folder_sizes.get(&d), Some(DirSize::Partial(0))) {
                        continue;
                    }
                    match sizes.get(&d) {
                        Some(&bytes) => {
                            v.folder_sizes.insert(d, DirSize::Done(rf_win::foldersize::FolderSize { bytes, ..Default::default() }));
                        }
                        // (a folder the hover card asked for is walked too: its own switch, not "Calculate folder sizes")
                        None if walk_unknown || v.hover_walk.as_deref() == Some(d.as_path()) => unknown.push(d),
                        None => {
                            v.folder_sizes.insert(d, DirSize::Unknown);
                        }
                    }
                }
                if !unknown.is_empty() {
                    v.walk_sizes(unknown, cx);
                }
                v.resort_for_sizes(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Measures `dirs` by walking them on the disk (the shared workers), the running totals shown as they grow.
    fn walk_sizes(&mut self, dirs: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.size_batches.push((rf_win::foldersize::SizeBatch::start(dirs.clone()), dirs));
        if self.size_polling {
            return;
        }
        self.size_polling = true;
        cx.spawn(async move |this, cx| {
            // quick first look (small folders and cache hits are done within milliseconds),
            // then running totals ten times a second
            let mut wait = std::time::Duration::from_millis(15);
            loop {
                cx.background_executor().timer(wait).await;
                wait = std::time::Duration::from_millis(100);
                let more = this
                    .update(cx, |v, cx| {
                        let (mut changed, mut finished) = (false, false);
                        for (b, dirs) in &v.size_batches {
                            for (i, d) in dirs.iter().enumerate() {
                                let now = DirSize::from(b.state(i));
                                if v.folder_sizes.get(d) != Some(&now) {
                                    finished |= matches!(now, DirSize::Done(_));
                                    v.folder_sizes.insert(d.clone(), now);
                                    changed = true;
                                }
                            }
                        }
                        v.size_batches.retain(|(b, _)| !b.finished());
                        if changed {
                            v.push_hover_size(cx);
                            // running totals only redraw; a finished size goes into the entries
                            // (a pass over every folder of the listing), not ten times a second
                            if finished {
                                v.resort_for_sizes(cx);
                            }
                            cx.notify();
                        }
                        let more = !v.size_batches.is_empty();
                        v.size_polling = more;
                        more
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
            }
        })
        .detach();
    }

    fn type_col_w(&self, cx: &App) -> Pixels {
        if self.is_search() {
            // location shares the free width with the name instead of squeezing it, until the user drags its divider (issue 2417)
            let free = f32::from(self.content_width) - 150. - 100. - 40. - self.gutter();
            px(location_width_now(self.location_live, self.col_prefs(cx).location_width, (free * 0.45).clamp(160., 460.)))
        } else {
            px(self.col_widths(cx)[2])
        }
    }

    /// Results from many folders (search, tag): entries carry their own parent folder.
    pub fn is_search(&self) -> bool {
        matches!(self.location(), Location::Search { .. } | Location::Tag(_) | Location::Library { .. })
    }

    /// Whether the listed items carry file-system paths (a folder, search hits, a tag's or library's page, or a shell namespace whose
    /// items resolve to files on disk; not a phone or Network, issue 1084).
    pub(crate) fn items_have_paths(&self) -> bool {
        self.is_search() || self.location().path().is_some() || shell_items_have_paths(&self.shell_items)
    }

    /// Folder containing entry `ei` (differs per entry in search results).
    pub(crate) fn parent_of(&self, ei: u32) -> Option<&std::path::Path> {
        if matches!(self.location(), Location::Shell { .. }) {
            return self.shell_items.get(ei as usize)?.fs_path.as_deref()?.parent();
        }
        match self.parents.get(ei as usize) {
            Some(p) => Some(p),
            None => self.location().path(),
        }
    }

    pub(crate) fn path_of(&self, ei: u32) -> Option<PathBuf> {
        if matches!(self.location(), Location::Shell { .. }) {
            // only items that are real files have a path; a phone's items have none
            return self.shell_items.get(ei as usize)?.fs_path.clone();
        }
        let name = &*self.entries.get(ei as usize)?.name;
        let dir = self.parent_of(ei)?;
        // a rename that has landed on the disk but not yet in the listing: the item is already under its new name (issues 580 and
        // 581: Enter pressed again at once opened the old name, "the folder does not exist")
        if let Some((old, new)) = &self.renamed
            && **old == *name
        {
            let renamed = dir.join(&**new);
            if renamed.exists() {
                return Some(renamed);
            }
        }
        Some(dir.join(name))
    }

    pub(crate) fn places_pinned_paths(&self, cx: &App) -> Vec<PathBuf> {
        self.places.read(cx).pinned.iter().map(|p| p.path.clone()).collect()
    }

    /// The drives "Send to" lists after the SendTo folder's entries, as Explorer's does: the removable and the network ones (root,
    /// name, icon).
    pub(crate) fn send_to_drives(&self, cx: &App) -> Vec<(PathBuf, String, gpui_kit::assets::IconName)> {
        use rf_win::drives::DriveKind;
        self.places
            .read(cx)
            .drives
            .iter()
            .filter(|d| matches!(d.kind, DriveKind::Removable | DriveKind::Network))
            .map(|d| (d.root.clone(), places::drive_name(d), places::drive_icon(d)))
            .collect()
    }

    pub(crate) fn refresh_places(&self, cx: &mut Context<Self>) {
        self.places.update(cx, |p, cx| p.refresh(cx));
    }

    /// The icon the list shows for `path`, one of the selected rows, once it has come (Windows' icon of its type).
    pub(crate) fn row_icon_of(&self, path: &Path, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let ei = self.selected.iter().copied().find(|&i| self.path_of(i).as_deref() == Some(path))?;
        let e = self.entries.get(ei as usize)?;
        let d = self.parent_of(ei)?.to_path_buf();
        self.images.update(cx, |c, cx| c.icon(&d, e, cx))
    }

    /// Item shown in the preview pane.
    pub fn preview_target(&self) -> Option<(PathBuf, Entry)> {
        // Home: the recent item a click selected (issue 440)
        if matches!(self.location(), Location::Home) {
            let path = self.home_selected.clone()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            return Some((path, Entry::new(&name, rf_core::EntryKind::File, 0, 0, 0, 0)));
        }
        let ei = self.cursor_entry()?;
        let e = self.entries.get(ei as usize)?;
        // (a rename that has landed on the disk but not yet in the listing: the row already shows
        // the new name, so the pane carries it too instead of Entry.name's old one — issue 3526)
        let mut e = e.clone();
        if let Some((old, new)) = &self.renamed
            && *e.name == **old
        {
            e.name = new.clone();
        }
        Some((self.path_of(ei)?, e))
    }

    pub(crate) fn entry(&self, ei: u32) -> &Entry {
        &self.entries[ei as usize]
    }

    /// Entry under the keyboard cursor, else the single selected entry.
    pub(crate) fn cursor_entry(&self) -> Option<u32> {
        // the cursor rests on an unselected item only after a Ctrl+arrow walk (`focus_walk`): keyboard commands (Quick Look
        // on Space, for one) then act on it; after any other change the cursor only answers when that item is selected
        self.cursor
            .and_then(|c| self.visible.get(c).copied())
            .filter(|ei| self.focus_walk || self.selected.contains(ei))
            .or_else(|| (self.selected.len() == 1).then(|| *self.selected.iter().next().unwrap()))
    }

    pub(crate) fn uses_multiline_rename(&self) -> bool {
        self.view_mode == ViewMode::Grid && self.grid_style == GridStyle::Tiles
    }

    pub(crate) fn set_renaming(
        &mut self,
        r: Option<(u32, RenameInput)>,
        sub: Option<Subscription>,
    ) {
        self.renaming = r;
        self._rename_sub = sub;
    }

    /// Select these names (in the current folder) as soon as they're listed: a paste or a copy
    /// into this folder shows what arrived, like Explorer does.
    pub(crate) fn select_when_listed(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        if names.is_empty() {
            return;
        }
        self.reselect_many = Some((names, Instant::now() + std::time::Duration::from_secs(6)));
        self.soft_reload(cx);
    }

    /// "Open file location" (a search result's, a shortcut's): the folder that holds `target`, with `target` selected. In this tab;
    /// held Ctrl opens a new tab and held Shift a new window (a Discord suggestion, 2026-12-07), read as the command is chosen.
    pub(crate) fn show_location(&mut self, target: &std::path::Path, cx: &mut Context<Self>) {
        let (Some(parent), Some(name)) = (target.parent(), target.file_name()) else { return };
        let (name, loc) = (name.to_string_lossy().into_owned(), Location::Path(parent.to_path_buf()));
        match location_way(key_held(VK_CONTROL), key_held(VK_SHIFT)) {
            LocationWay::Here => {
                self.set_reselect(name);
                self.navigate(loc, cx);
            }
            LocationWay::NewTab => cx.emit(FolderEvent::OpenInNewTabSelecting(loc, name)),
            // (a window of its own with the file selected: what a second launch with Explorer's `/select,` gives)
            LocationWay::NewWindow => crate::dock::actions::run_rustyfiles(crate::dock::actions::show_in_folder_args(target)),
        }
    }

    pub(crate) fn set_reselect(&mut self, name: String) {
        // When This PC opens Home, the drive is a tile and there is no row listing to wait for.
        if matches!(self.location(), Location::Home) && Path::new(&name).is_absolute() {
            self.home_tile = None;
            self.home_selected = Some(PathBuf::from(name));
            return;
        }
        self.reselect = Some(name);
        self.reselect_renamed = false;
    }

    /// [`set_reselect`] for an item just renamed: the listing that shows the new name selects it, unless the user has gone on to
    /// another item by then.
    pub(crate) fn set_reselect_renamed(&mut self, name: String) {
        self.reselect = Some(name);
        self.reselect_renamed = true;
    }

    /// Selects `name` and scrolls to it: now when the folder is listed, or once it is.
    pub(crate) fn select_now(&mut self, name: String, cx: &mut Context<Self>) {
        self.set_reselect(name);
        if !self.loading {
            self.apply_reselect(cx);
        }
        cx.notify();
    }

    pub(crate) fn clear_reselect(&mut self) {
        self.reselect = None;
        self.rename_after_load = false;
        self.menu_after_load = None;
    }

    /// A right-click on an item in another column of the columns layout: that column becomes the list's, the item is selected and
    /// its menu shows. WHY (issue 183: "When right-clicking on the last column ... it closes and goes back to the previous
    /// column"): the press went through to the list's background, which took it as a click on nothing and cleared the selection,
    /// and the column of the selected folder went away.
    fn menu_in_column(&mut self, dir: PathBuf, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.col_pick = None;
        self.col_carry = self.col_scrolls.get(&dir).map(|h| h.0.borrow().base_handle.offset().y);
        self.menu_after_load = Some(window.window_handle());
        self.set_reselect(name);
        self.navigate(Location::Path(dir), cx);
    }

    /// A right-click on the empty space of another column of the columns layout: that column becomes the list's, nothing is
    /// selected, and the folder's own menu shows once it is listed (issue 1306).
    fn background_menu_in_column(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.col_pick = None;
        self.clear_reselect();
        self.place_back = self.col_scrolls.get(&dir).map(|h| (dir.clone(), h.0.borrow().base_handle.offset().y));
        self.col_no_autoselect = Some(dir.clone());
        self.bg_menu_after_load = Some((dir.clone(), window.window_handle()));
        self.navigate(Location::Path(dir), cx);
    }

    /// A rename is being carried out: the row of `old` shows `new` until the listing has the new name (see `renamed`).
    pub(crate) fn show_renamed(&mut self, old: &str, new: &str) {
        self.renamed = Some((old.into(), new.into()));
    }

    /// A rename did not happen (the answer was no, the name was taken, the system refused): the row shows its own name again.
    pub(crate) fn rename_failed(&mut self, cx: &mut Context<Self>) {
        self.clear_reselect();
        if self.renamed.take().is_some() {
            cx.notify();
        }
    }

    /// Whether this view is the list of an Open/Save window.
    pub(crate) fn is_picking(&self) -> bool {
        self.picking
    }

    /// Open/Save dialog mode: which files show (patterns like "*.txt;*.md", empty = all; none
    /// when picking a folder), and opening a file picks it.
    pub(crate) fn set_picking(&mut self, patterns: String, folders_only: bool, cx: &mut Context<Self>) {
        self.picking = true;
        if self.filter.patterns != patterns || self.filter.folders_only != folders_only {
            self.filter.patterns = patterns;
            self.filter.folders_only = folders_only;
            self.rebuild_visible();
            cx.notify();
        }
    }

    pub(crate) fn request_rename(&mut self) {
        self.pending_rename = true;
    }

    /// A new item was created; select it and, when `open_rename` is set (Settings › "Rename a new item right away"), start its
    /// rename box as soon as the watcher lists it (discussion 2907). Off, the new item is only selected.
    pub(crate) fn expect_new_item(&mut self, name: Option<String>, open_rename: bool, cx: &mut Context<Self>) {
        if let Some(n) = name {
            self.reselect = Some(n);
            self.rename_after_load = open_rename;
            self.soft_reload(cx);
        }
    }

    /// [`expect_new_item`] for a listing that is already on its way, so no reload of our own: inside an archive, the write
    /// rereads the archive when it finishes, and that listing selects the new item and, with `open_rename`, opens its rename box.
    pub(crate) fn expect_new_item_listed(&mut self, name: String, open_rename: bool) {
        self.set_reselect(name);
        self.rename_after_load = open_rename;
    }

    /// A middle click on a folder opens it in a new tab, in every view (issue 245: only Details did).
    /// A wheel click (on empty space, a file, or a Settings page) starts the locked auto-scroll of Windows' lists: the list scrolls by
    /// how far the pointer is above or below the spot of the click, until the next click or a key (Discord, 2026-12-01: "Apps should
    /// enable locked auto-scrolling"). Held and moved, it ends when the wheel is let go. A wheel click on a folder still opens it in a
    /// new tab (it stops the press before it gets here). Not in the Columns view (it scrolls sideways) or the pages of their own.
    ///
    /// Each step is taken once a frame, off the frame that just ran, not on a timer of its own: a 16 ms timer and a screen's 16.67 ms
    /// frames beat against each other, so one frame showed two steps and the next none, and a folder full of pictures (whose frames
    /// take longer) pushed the timer behind - the list jumped instead of running (2026-12-07: the wheel click's scroll was not
    /// smooth).
    fn begin_autoscroll(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.autoscroll.take().is_some() {
            cx.notify();
            return;
        }
        let handle = match self.location() {
            // (the What's new page scrolls with the same handle: only the shown page's tab draws it)
            Location::Settings | Location::WhatsNew => self.settings_scroll.clone(),
            Location::Home | Location::DiskUsage(_) | Location::Downloads | Location::RecycleBin => return,
            _ if self.view_mode == ViewMode::Columns => return,
            _ => self.scroll.0.borrow().base_handle.clone(),
        };
        if handle.max_offset().y <= px(0.) {
            return;
        }
        cx.stop_propagation();
        self.autoscroll = Some(AutoScroll { anchor: at, handle, began: Instant::now(), last: Instant::now() });
        cx.notify();
        self.autoscroll_next_frame(window, cx);
    }

    /// One step of the auto-scroll a frame, scheduled from the frame that just ran: the list then moves at the screen's pace, and a
    /// slow frame is a bigger step of the same speed, not a jump (see [`Self::begin_autoscroll`]). Registering the next callback also
    /// asks for the next frame, so the scroll keeps going while the pointer rests inside the spot's circle and nothing else moves.
    fn autoscroll_next_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            if this.autoscroll_tick(window, cx) {
                this.autoscroll_next_frame(window, cx);
            }
        });
    }

    /// A drag over the list, `speed` pixels a frame from [`drag_edge_speed`] (0: away from the edges). Near an edge the list scrolls
    /// by itself while the drag stays there, as File Explorer's does.
    ///
    /// WHY (Discord, 2026-12-04: "If the list too long, dragging the files not scrolling automatically"). A file dragged to a folder
    /// further down a long list could not reach it: the wheel does not turn while a drag holds the button, so the drag had to be
    /// given up. Windows' drag loop repeats the drag-over event while the pointer rests, but not in a steady rhythm, so the scroll
    /// runs on a timer of its own and stops once no drag event has come for a moment (the drag left the list, or ended).
    /// The convert ring's part of a drag move at `at` (the list's own coordinates): whether the ring owns the drop effect, whether
    /// it changed (to draw again), and the number of a rest to time (`ring_open` after `convert_ring::DWELL`).
    ///
    /// The ring opens when the pointer rests (`convert_ring::DWELL`) over the list of the folder every dragged file comes from: a
    /// drop there would do nothing, so the pause can mean "convert". It closes when the pointer leaves it, the drag ends, or the
    /// files are let go (`ring_drop`).
    fn ring_drag_move(&mut self, at: Point<Pixels>, paths: &[PathBuf], enabled: bool) -> (bool, bool, Option<u64>) {
        use crate::convert_ring as cr;
        let dir = self.current_dir();
        let r = &mut self.ring;
        r.seen = Some(Instant::now());
        if let Some(ring) = r.open.as_mut() {
            let d = at - ring.center;
            match cr::hit(f32::from(d.x), f32::from(d.y), ring.targets.len()) {
                // (left the ring: the drag goes on as any other)
                None => {
                    r.end();
                    r.seen = Some(Instant::now());
                    return (false, true, None);
                }
                Some(h) => {
                    let changed = ring.hot != h;
                    if changed {
                        ring.hot = h;
                        ring.hot_since = Instant::now();
                    }
                    // a format: a copy is made; the middle: nothing happens
                    gpui_platform_windows::dnd_hint::set(if h.is_some() { gpui_platform_windows::dnd_hint::COPY } else { gpui_platform_windows::dnd_hint::NONE });
                    return (true, changed, None);
                }
            }
        }
        if !enabled {
            return (false, false, None);
        }
        // the files, and whether they all come from here, once per drag (a drag may hold thousands of paths)
        let same = r.paths.as_ref().is_some_and(|(p, _)| p.len() == paths.len() && p.first() == paths.first());
        if !same {
            let here = dir.as_deref().is_some_and(|d| !paths.is_empty() && paths.iter().all(|p| p.parent() == Some(d)));
            r.paths = Some((std::rc::Rc::new(paths.to_vec()), here));
            r.rest = None;
        }
        if !r.paths.as_ref().is_some_and(|(_, here)| *here) || r.rest.is_some_and(|(p, _)| cr::still(p, at)) {
            return (false, false, None);
        }
        r.serial += 1;
        r.rest = Some((at, r.serial));
        (false, false, Some(r.serial))
    }

    /// Opens the convert ring where the pointer has rested since timer `serial` began, if it still rests there mid-drag.
    fn ring_open(&mut self, serial: u64, cx: &mut Context<Self>) {
        use crate::convert_ring as cr;
        let r = &mut self.ring;
        let Some((center, s)) = r.rest else { return };
        if s != serial || r.open.is_some() || !cx.has_active_drag() || r.seen.is_none_or(|t| t.elapsed() > cr::QUIET) {
            return;
        }
        // Issue 4576: do not pop up the convert ring over a folder or program drop target where a
        // drop or spring-open is intended; clear `rest` so moving slightly onto empty space can arm again.
        if r.target_blocks_open(Instant::now()) {
            r.rest = None;
            return;
        }
        let Some((paths, true)) = r.paths.clone() else { return };
        let mut targets = cr::targets_of(crate::ctx_menu::convert_rows(&paths).unwrap_or_default());
        targets.truncate(cr::MAX_TARGETS);
        if targets.is_empty() {
            return;
        }
        let center = cr::fit_center(center + self.content_origin, self.viewport, targets.len()) - self.content_origin;
        let r = &mut self.ring;
        r.show(cr::Ring::new(center, targets, serial, cr::Mode::Drag));
        gpui_platform_windows::dnd_hint::set(gpui_platform_windows::dnd_hint::NONE);
        cx.notify();
        // (Esc, or the drag left the window: no drop comes, the drag events stop)
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let go = this
                    .update(cx, |v, cx| {
                        if v.ring.open.as_ref().is_none_or(|r| r.serial != serial || r.mode != cr::Mode::Drag) {
                            return false;
                        }
                        if !cx.has_active_drag() || v.ring.seen.is_none_or(|t| t.elapsed() > cr::QUIET) {
                            v.ring.end();
                            cx.notify();
                            return false;
                        }
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        })
        .detach();
    }

    /// The files let go on the open ring (or a click on it): the slice under the pointer converts them, or opens its settings when it
    /// was held (`convert_ring::HOLD_MS`); in the hole or away from the ring nothing happens.
    fn ring_drop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_edge = None;
        // If the chosen slice has a submenu (e.g. MOV -> ProRes profiles), open it in place instead of closing the ring.
        if let Some(ring) = self.ring.open.as_mut()
            && let Some(i) = ring.hot
            && ring.targets.get(i).is_some_and(|t| t.children.is_some())
        {
            if ring.enter_sub(i) {
                self.ring.serial += 1;
                ring.serial = self.ring.serial;
                let n = ring.targets.len();
                let center = crate::convert_ring::fit_center(ring.center + self.content_origin, self.viewport, n) - self.content_origin;
                ring.center = center;
                cx.notify();
                return;
            }
        }
        let Some(ring) = self.ring.end() else { return };
        cx.notify();
        let options = ring.options_armed();
        if let Some(t) = ring.hot.and_then(|i| ring.targets.get(i)) {
            let run = t.run.clone();
            // (after this listener: the work may reach back into this view)
            window.defer(cx, move |window, cx| {
                if options {
                    crate::ctx_menu::with_options(|| run(window, cx));
                } else {
                    run(window, cx);
                }
            });
        }
    }

    /// A middle click on a file opens the convert ring around the pointer for it, or for the selection when the file is part of it
    /// (the user, 2026-12-10: "mouse orta tık mı yapsak?"). `at` in window coordinates. False when the converter has nothing for them.
    fn open_ring_by_click(&mut self, ei: u32, at: Point<Pixels>, cx: &mut Context<Self>) -> bool {
        use crate::convert_ring as cr;
        let menu = &cx.global::<crate::settings::Settings>().menu;
        // (the ring has its own switch and the context menu Convert switch only hides the menu row so it must not stop the ring: issue 4056)
        if !menu.convert_ring || self.ring.open.is_some() {
            return false;
        }
        let paths = if self.selected.contains(&ei) { self.selection_paths() } else { self.path_of(ei).into_iter().collect() };
        let mut targets = cr::targets_of(crate::ctx_menu::convert_rows(&paths).unwrap_or_default());
        targets.truncate(cr::MAX_TARGETS);
        if targets.is_empty() {
            return false;
        }
        self.ring.serial += 1;
        let center = cr::fit_center(at, self.viewport, targets.len()) - self.content_origin;
        self.ring.show(cr::Ring::new(center, targets, self.ring.serial, cr::Mode::Click));
        cx.notify();
        true
    }

    fn drag_near_edge(&mut self, speed: f32, window: &mut Window, cx: &mut Context<Self>) {
        if speed == 0. {
            self.drag_edge = None;
            return;
        }
        let running = self.drag_edge.is_some();
        self.drag_edge = Some((speed, Instant::now()));
        if running || self.view_mode == ViewMode::Columns {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let go = this
                    .update(cx, |v, cx| {
                        let Some((speed, seen)) = v.drag_edge else { return false };
                        // (no drag event for a while: the drag has left the list or ended)
                        if seen.elapsed() > Duration::from_millis(300) {
                            v.drag_edge = None;
                            return false;
                        }
                        let handle = v.scroll.0.borrow().base_handle.clone();
                        let (off, max) = (handle.offset(), handle.max_offset());
                        let y = (f32::from(off.y) - speed).clamp(-f32::from(max.y), 0.);
                        if (y - f32::from(off.y)).abs() > f32::EPSILON {
                            handle.set_offset(point(off.x, px(y)));
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !go {
                    break;
                }
            }
        })
        .detach();
    }

    /// One frame of the auto-scroll: false when it has ended.
    fn autoscroll_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(a) = self.autoscroll.as_mut() else { return false };
        let now = Instant::now();
        let dt = now.saturating_duration_since(a.last);
        a.last = now;
        let step = autoscroll_frame_step(f32::from(window.mouse_position().y - a.anchor.y), dt);
        if step != 0. {
            let (off, max) = (a.handle.offset(), a.handle.max_offset());
            let y = (f32::from(off.y) - step).clamp(-f32::from(max.y), 0.);
            if (y - f32::from(off.y)).abs() > f32::EPSILON {
                a.handle.set_offset(point(off.x, px(y)));
                cx.notify();
            }
        }
        true
    }

    fn end_autoscroll(&mut self, cx: &mut Context<Self>) {
        if self.autoscroll.take().is_some() {
            cx.notify();
        }
    }

    /// A wheel click on a folder opens it in a new tab, in front or behind as Settings › "Always switch to a folder opened in a new tab" says;
    /// with Shift held, the other way this once, as in browsers: a key that turns the choice
    /// round for one click.
    fn middle_open(&mut self, vi: usize, shift: bool, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(&ei) = self.visible.get(vi) else { return };
        let Some(p) = self.path_of(ei) else { return };
        let front = cx.global::<crate::settings::Settings>().focus_new_tab != shift;
        let tab = move |p: PathBuf| if front { FolderEvent::OpenInFrontTab(Location::Path(p)) } else { FolderEvent::OpenInBackgroundTab(Location::Path(p)) };
        if self.entries[ei as usize].is_dir() {
            cx.stop_propagation();
            cx.emit(tab(p));
        } else if is_lnk(&p) {
            // a shortcut to a folder opens that folder in a tab, as the folder itself would (issue 991); the link is read off the UI thread
            cx.stop_propagation();
            cx.spawn(async move |this, cx| {
                let folder = cx.background_executor().spawn(async move { shortcut_folder(&p) }).await;
                if let Some(dir) = folder {
                    let _ = this.update(cx, |_, cx| cx.emit(tab(dir)));
                }
            })
            .detach();
        } else if self.open_ring_by_click(ei, at, cx) {
            // a file: its convert ring (the wheel's own auto-scroll is not started under it)
            cx.stop_propagation();
        }
    }

    fn on_background_right_down(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        crate::hover_tip::press(cx);
        self.hover_pick = None;
        self.right_press = None;
        window.focus(&self.focus, cx);
        self.selected.clear();
        self.focus_walk = false;
        cx.notify();
        self.show_context_menu(true, window, cx);
    }

    /// `at`: where the press was, when the list follows the button (a drag, or the menu on the release); `None` opens the menu now.
    fn on_row_right_down(&mut self, vi: usize, at: Option<Point<Pixels>>, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        crate::hover_tip::press(cx);
        self.hover_pick = None;
        // The row being renamed: a right click is the name box's own (its Cut, Copy, Paste menu). The row took it, gave the list
        // the keyboard and so ended the rename (Discord: "right-click inside the text field to paste ... causes rf to exit the
        // renaming mode").
        if self.renaming.as_ref().is_some_and(|(ei, _)| self.visible.get(vi) == Some(ei)) {
            return;
        }
        window.focus(&self.focus, cx);
        let on = self.visible.get(vi).copied();
        if let Some(ei) = on {
            if !self.selected.contains(&ei) {
                self.select_only(vi);
                self.reveal_item(vi);
            }
        }
        cx.notify();
        match at {
            Some(at) => self.right_press = on.map(|ei| (at, ei)),
            None => self.show_context_menu(false, window, cx),
        }
    }

    // ---------- opening ----------

    /// Shell folders (phones…): opens what only the shell can open. Returns false for items
    /// that are real files or folders (they go the ordinary way through `path_of`).
    fn open_shell_entry(&mut self, ei: u32, cx: &mut Context<Self>) -> bool {
        let Some(child) = self.shell_items.get(ei as usize).cloned() else { return true };
        let loc = if child.is_folder {
            match &child.fs_path {
                Some(p) if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("library-ms")) => {
                    Location::Library { file: p.clone(), name: child.name.clone() }
                }
                Some(_) => return false,
                // a network computer (`\nas`) is a path to us, the shell lists its shares
                None if child.parsing.starts_with(r"\\") => Location::Path(PathBuf::from(&child.parsing)),
                None => Location::Shell { parsing: child.parsing.clone(), name: child.name.clone() },
            }
        } else {
            if child.fs_path.is_some() {
                return false;
            }
            // an item on a phone: the shell fetches it and opens it with its default app
            // (a dialog asking for a file cannot be answered with one)
            if !self.picking {
                let parsing = child.parsing;
                std::thread::spawn(move || {
                    if let Err(e) = rf_win::shellfolder::open(&parsing) {
                        log::warn!("open {parsing}: {e:#}");
                    }
                });
            }
            return true;
        };
        if cx.global::<crate::settings::Settings>().open_folders_in_new_tab {
            cx.emit(FolderEvent::OpenInNewTab(loc));
        } else {
            self.navigate(loc, cx);
        }
        true
    }

    /// Ctrl+Enter: the file under the cursor shows in DirectLook, the app's own viewer, whatever its type and whatever program Enter
    /// (or a double click) gives it to. False, and the key goes on, where there is no such file: a folder, the ".." row, Home, a
    /// phone's folder (its items have no path DirectLook can read), a rename, an Open / Save window, or DirectLook turned off.
    pub(crate) fn open_in_directlook(&mut self, cx: &mut Context<Self>) -> bool {
        if self.renaming.is_some() || self.picking || !cx.global::<crate::settings::Settings>().directlook_enabled {
            return false;
        }
        if matches!(self.location(), Location::Home | Location::Shell { .. }) || self.parent_row_focused(cx) {
            return false;
        }
        let Some((path, e)) = self.preview_target() else { return false };
        if e.is_dir() {
            return false;
        }
        crate::workspace::show_in_quick_look(path, e.size);
        cx.notify();
        true
    }

    /// The selected items of a shell folder, in list order.
    pub(crate) fn selection_shell(&self) -> Vec<rf_win::shellfolder::ShellChild> {
        // (as on a disk: with Total Commander's keys and nothing marked, the item under the cursor; such an item has no path to be
        // found by, so it is taken from its place in the shell list)
        self.acted_on().into_iter().filter_map(|i| self.shell_items.get(i as usize).cloned()).collect()
    }

    /// The item's new path when it was just renamed and the rename has not landed on the disk yet.
    fn pending_rename(&self, ei: u32) -> Option<PathBuf> {
        let (old, new) = self.renamed.as_ref()?;
        if **old != *self.entries.get(ei as usize)?.name {
            return None;
        }
        let target = self.parent_of(ei)?.join(&**new);
        (!target.exists()).then_some(target)
    }

    /// The address field was given the path of a FILE (`workspace/address_cmd.rs`): the caller has navigated to its folder; once
    /// that is listed the file is selected and opened as a double-click would (`apply_reselect`).
    pub(crate) fn open_file_after_load(&mut self, file: PathBuf, _cx: &mut Context<Self>) {
        self.open_after_load = Some(file);
    }

    fn open_entry(&mut self, ei: u32, cx: &mut Context<Self>) {
        if matches!(self.location(), Location::Shell { .. }) && self.open_shell_entry(ei, cx) {
            return;
        }
        // Enter right after a rename (issues 580 and 581, again on 1.0.6: "quickly pressing Enter after renaming doesn't open it"): the
        // row already shows the new name but the rename lands on the disk a moment later, and the old path opened meanwhile was gone
        // by then. The open waits for the new name (3 s at the most; a rename that fails or is declined opens nothing).
        if let Some(target) = self.pending_rename(ei) {
            let old = self.entries[ei as usize].name.clone();
            cx.spawn(async move |this, cx| {
                for _ in 0..150 {
                    if target.exists() {
                        break;
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(20)).await;
                }
                if !target.exists() {
                    return;
                }
                let new = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let _ = this.update(cx, |v, cx| {
                    // (the listing may have the new name by now, or still the old one, which `path_of` maps to the new path)
                    let at = v.entries.iter().position(|e| *e.name == *new).or_else(|| v.entries.iter().position(|e| *e.name == *old));
                    if let Some(at) = at {
                        v.open_entry(at as u32, cx);
                    }
                });
            })
            .detach();
            return;
        }
        let Some(path) = self.path_of(ei) else { return };
        let e = &self.entries[ei as usize];
        // a later part of a split archive opens the whole archive, from its first part when that is listed here too
        let first = crate::archive_view::first_part(&path)
            .filter(|f| f.file_name().and_then(|n| n.to_str()).is_some_and(|n| self.entries.iter().any(|x| *x.name == *n)));
        // (in an Open dialog an archive is a file to hand to the program, as in Explorer's: issue 283, a zip picked to upload
        // somewhere opened as a folder instead)
        let browse = !e.is_dir()
            && !self.picking
            && cx.global::<crate::settings::Settings>().browse_archives
            && crate::archive_view::is_browsable(first.as_deref().unwrap_or(&path))
            && !crate::archive_view::runs_as_program(&path);
        let path = if browse { first.unwrap_or(path) } else { path };
        // an archive goes where the setting says (its own tab or window, the other pane, or here as a folder)
        let archive_to = archive_destination(cx.global::<crate::settings::Settings>().archives_open_in, e.is_dir());
        if browse && archive_to == crate::settings::ArchiveOpen::NewWindow {
            cx.emit(FolderEvent::OpenInNewWindow(Location::Path(path)));
        } else if browse && archive_to == crate::settings::ArchiveOpen::NewTab {
            cx.emit(FolderEvent::OpenInNewTab(Location::Path(path)));
        } else if browse && archive_to == crate::settings::ArchiveOpen::OtherPane {
            cx.emit(FolderEvent::OpenArchiveInOtherPane(Location::Path(path)));
        } else if e.is_dir() || browse {
            if cx.global::<crate::settings::Settings>().open_folders_in_new_tab {
                cx.emit(FolderEvent::OpenInNewTab(Location::Path(path)));
            } else {
                self.navigate(Location::Path(path), cx);
            }
        } else if !self.picking && is_library_file(&path) {
            // A `.library-ms` file listed in a folder (the Libraries folder under AppData opened by hand) opens as the library, here
            // (issue 3280: it went to the shell, which opens Windows' own window, and with the sidebar's libraries off nothing here did).
            let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let at = Location::Library { file: path, name };
            if cx.global::<crate::settings::Settings>().open_folders_in_new_tab {
                cx.emit(FolderEvent::OpenInNewTab(at));
            } else {
                self.navigate(at, cx);
            }
        } else if self.picking && is_lnk(&path) {
            // a shortcut to a folder opens the folder in the dialog, one to a file is picked as before (issue 1298)
            self.open_shortcut(path, cx);
        } else if self.picking {
            cx.emit(FolderEvent::Picked(vec![path]));
        } else if is_lnk(&path) {
            self.open_shortcut(path, cx);
        } else if crate::workspace::opens_in_look(&path, cx) {
            // Settings → DirectLook → "Open pictures in DirectLook": the picture shows in the preview window instead of going to
            // the system's photo viewer, so the arrows in it (and on it) step through the folder it lies in
            crate::workspace::open_in_quick_look(path, e.size);
        } else {
            open_in_background_sorted(path, self.sort.key, self.sort.dir == SortDir::Asc, cx);
        }
    }

    /// A `.lnk` file: one that points at a folder opens that folder here, as a folder would (a user on Discord, 2026-11-20: it opened
    /// in Explorer); any other goes to the shell as before. The link is read off the UI thread (COM, and a target that has to wake up).
    fn open_shortcut(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let link = path.clone();
            let folder = cx.background_executor().spawn(async move { shortcut_folder(&link) }).await;
            let _ = this.update(cx, |this, cx| match folder {
                Some(dir) if cx.global::<crate::settings::Settings>().open_folders_in_new_tab && !this.picking => {
                    cx.emit(FolderEvent::OpenInNewTab(Location::Path(dir)))
                }
                Some(dir) => this.navigate(Location::Path(dir), cx),
                None if this.picking => cx.emit(FolderEvent::Picked(vec![path])),
                None => open_in_background(path, cx),
            });
        })
        .detach();
    }

    /// The context menu's Open. In an Open / Save window it opens the selected files in their own programs, as Explorer's menu does
    /// there, so a file can be looked at before it is chosen (issue 4462: it picked the file, which is what Enter and a double click
    /// are for). Everywhere else, and for folders and shell items, it is the same as Enter.
    pub fn open_from_menu(&mut self, cx: &mut Context<Self>) {
        if !self.picking || self.home_target().is_some() || matches!(self.location(), Location::Shell { .. }) {
            return self.open_selected(cx);
        }
        let sel = self.acted_on();
        let files: Vec<PathBuf> = sel.iter().filter(|&&i| !self.entries[i as usize].is_dir()).filter_map(|&i| self.path_of(i)).collect();
        if sel.is_empty() || files.len() != sel.len() {
            return self.open_selected(cx);
        }
        let (key, asc) = (self.sort.key, self.sort.dir == SortDir::Asc);
        for path in files {
            open_in_background_sorted(path, key, asc, cx);
        }
    }

    pub fn open_selected(&mut self, cx: &mut Context<Self>) {
        // Home's recent item, from rustyfiles' menu on it
        if let Some(path) = self.home_target() {
            if path.is_dir() {
                self.navigate(Location::Path(path), cx);
            } else {
                open_in_background(path, cx);
            }
            return;
        }
        if self.home_enter(cx) {
            return;
        }
        let sel: Vec<u32> = match self.cursor.and_then(|c| self.visible.get(c)).copied() {
            Some(c) if self.selected.len() <= 1 => vec![c],
            _ => self.selected.iter().copied().collect(),
        };
        if sel.is_empty() {
            // Enter on nothing in an Open/Save window: its OK button, as in Windows' own (issue 1237: a folder picker took Enter
            // only after a click on "Select Folder")
            if self.picking {
                cx.emit(FolderEvent::Picked(Vec::new()));
            }
            return;
        }
        if sel.len() == 1 {
            self.open_entry(sel[0], cx);
        } else if self.picking {
            let files: Vec<PathBuf> = sel.iter().filter(|&&i| !self.entries[i as usize].is_dir()).filter_map(|&i| self.path_of(i)).collect();
            if !files.is_empty() {
                cx.emit(FolderEvent::Picked(files));
            }
        } else {
            let mut in_archive = Vec::new();
            // plain files go to their programs together, as File Explorer hands a selection over (issue 1363: of several songs a
            // player that keeps one copy running took one or two, each having been started on its own)
            let mut plain = Vec::new();
            // several folders open in tabs of their own, behind this one (discussion 1869: Enter on them did nothing)
            let mut folders = Vec::new();
            for i in sel {
                if self.entries[i as usize].is_dir() {
                    folders.extend(self.path_of(i));
                } else {
                    if let Some(p) = self.path_of(i) {
                        if crate::nav_touch::may_hold_archive(&p) && !p.exists() && crate::archive_view::split(&p).is_some() {
                            // extracted together, one Status Center entry
                            in_archive.push(p);
                        } else if rf_win::ftp::is_remote(&p) {
                            // (an SFTP item is refused there with the read-only notice; given to the shell, its address would open
                            // whatever program claims sftp:// links)
                            open_in_background(p, cx);
                        } else {
                            plain.push(p);
                        }
                    }
                }
            }
            if !plain.is_empty() {
                let sort = self.sort;
                std::thread::spawn(move || rf_win::openrules::open_many(plain, sort));
            }
            crate::archive_view::open_items(cx, in_archive);
            for dir in folders {
                cx.emit(FolderEvent::OpenInBackgroundTab(Location::Path(dir)));
            }
        }
    }

    // ---------- rendering ----------

    /// Column widths (modified, created, type, size, tags, git, sync): the live drag, else Settings, with every column nobody has
    /// dragged at the width its content measures (`auto_cols.rs`).
    /// …then the commit columns at 7..11 and the modified age at 11.
    fn col_widths(&self, cx: &App) -> [f32; 12] {
        self.col_live.unwrap_or_else(|| {
            let c = self.col_prefs(cx);
            let (a, b, g) = (c.widths, c.extra_widths, c.git_widths);
            self.auto_cols.apply([a[0], a[1], a[2], a[3], b[0], b[1], b[2], g[0], g[1], g[2], g[3], c.modified_age_width].map(f32::from))
        })
    }

    /// The Name column is about a third of the list by default in the Explorer look; otherwise the other columns leave the spare room.
    fn name_fixed(&self, cx: &App) -> Option<f32> {
        let w = self.name_live.or_else(|| {
            let w = self.col_prefs(cx).name_width;
            if w > 0 {
                Some(f32::from(w))
            } else if cx.global::<crate::settings::Settings>().windows_file_explorer_theme {
                Some((f32::from(self.content_width) * 0.33).clamp(180., 480.))
            } else {
                None
            }
        })?;
        // A width saved in a wider pane is capped to this one, as the drag and the fit cap it.
        let most = f32::from(self.content_width) - 20. - self.gutter() - 60.;
        Some(if self.content_width > px(0.) { w.min(most.max(120.)) } else { w })
    }

    /// The Name column's width now, after its saved and live widths are considered.
    fn name_now(&self, cx: &App) -> f32 {
        self.name_fixed(cx).unwrap_or_else(|| 180. + self.spare_width(cx))
    }

    /// Which Details columns show: the ones turned on that make sense here (git inside a
    /// repository, sync with cloud files, location in search), then as many as fit the pane
    /// in priority order — the name column keeps at least 180 px.
    fn visible_cols(&self, cx: &App) -> Cols {
        let c = self.col_prefs(cx);
        let cloud = c.sync && self.location().path().is_some() && {
            match self.cloud_cache.get() {
                Some((g, any)) if g == self.entries_gen => any,
                _ => {
                    // (or a folder marked only by its Cloud Files tag, issue 1719; the pinned attribute alone is no sync, issue 3437)
                    let any = self.entries.iter().any(|e| rf_core::sortkeys::sync_rank(e) != rf_core::sortkeys::SYNC_NONE);
                    self.cloud_cache.set(Some((self.entries_gen, any)));
                    any
                }
            }
        };
        let w = self.col_widths(cx);
        // Every column that is on and makes sense here is shown: what does not fit the pane is scrolled to sideways, with the Name
        // column standing still (issues 342, 372). Columns that did not fit were left out, without a word, and widening the Name
        // column made the ones after it go.
        let take = |want: bool, _width: f32| -> bool { want };
        let size = take(c.size, w[3]);
        let modified = take(c.modified, w[0]);
        let kind = take(c.kind, f32::from(self.type_col_w(cx)));
        let git = take(c.git && self.git.is_some(), w[5]);
        // (the tag column only where an item has a tag, as the Git column only inside a repository; not in shell folders, issue 1084)
        let tags = take(tags_col_shown(c.tags, self.is_search(), self.location().path().is_some(), self.auto_cols.tags_any), w[4]);
        let sync = take(cloud, w[6]);
        let created = take(c.created && !self.is_search(), w[1]);
        let repo = self.git.is_some() && !self.is_search();
        let message = take(c.git_message && repo, w[7]);
        let date = take(c.git_date && repo, w[9]);
        let author = take(c.git_author && repo, w[8]);
        let hash = take(c.git_hash && repo, w[10]);
        let modified_age = heat_column(cx.global::<crate::settings::Settings>()) && self.view_mode == ViewMode::Details;
        Cols { modified, modified_age, created, kind, size, tags, git, sync, commit: [message, author, date, hash] }
    }

    /// The Details columns after Name, sideways: how wide they are together, and how much of that the pane shows beside the Name
    /// column. More than it shows is scrolled to (`h_off`).
    fn sideways_room(&self, cx: &App) -> (f32, f32) {
        let used = self.used_width(cx);
        let avail = f32::from(self.content_width) - 20. - self.gutter();
        (used, (avail - self.name_now(cx)).max(0.).min(used))
    }

    /// The widths the columns after Name are drawn at, with a column the pane's right edge cuts through only as wide as what shows
    /// of it, so its text fits there and ends with "…".
    fn drawn_widths(&self, cx: &App) -> DrawnWidths {
        let props = self.props_visible(cx).iter().map(|(_, c)| f32::from(c.width)).collect();
        let mut drawn = DrawnWidths { cols: self.col_widths(cx), kind: self.type_col_w(cx), props, cut: None };
        let (used, shown) = self.sideways_room(cx);
        if used <= shown {
            return drawn;
        }
        let vis = self.visible_cols(cx);
        // the columns as they stand from the left, by their place in `cols` (the Type column's width is `kind`), then the property ones
        let order: Vec<usize> = col_order(&self.col_prefs(cx).order)
            .into_iter()
            .filter_map(|k| {
                let (on, i) = match k {
                    ColKey::Tags => (vis.tags, 4),
                    ColKey::Git => (vis.git, 5),
                    ColKey::Sync => (vis.sync, 6),
                    ColKey::GitMessage => (vis.commit[0], 7),
                    ColKey::GitAuthor => (vis.commit[1], 8),
                    ColKey::GitDate => (vis.commit[2], 9),
                    ColKey::GitHash => (vis.commit[3], 10),
                    ColKey::Modified => (vis.modified, 0),
                    ColKey::ModifiedAge => (vis.modified_age, AGE_COL),
                    ColKey::Created => (vis.created, 1),
                    ColKey::Kind => (vis.kind, 2),
                    ColKey::Size => (vis.size, 3),
                };
                on.then_some(i)
            })
            .collect();
        let mut widths: Vec<f32> = order.iter().map(|&i| if i == 2 { f32::from(drawn.kind) } else { drawn.cols[i] }).collect();
        widths.extend_from_slice(&drawn.props);
        let cut = cut_at(&widths, self.h_off + shown);
        for (n, &i) in order.iter().enumerate() {
            if cut[n] < widths[n] {
                drawn.cut = Some(i);
            }
            if i == 2 {
                drawn.kind = px(cut[n]);
            } else {
                drawn.cols[i] = cut[n];
            }
        }
        drawn.props = cut[order.len()..].to_vec();
        drawn
    }

    /// How far the columns after Name can be scrolled sideways (0: they all fit).
    fn sideways_most(&self, cx: &App) -> f32 {
        let (used, shown) = self.sideways_room(cx);
        (used - shown).max(0.)
    }

    /// The columns after Name are scrolled sideways by `dx` more (a wheel, the bar).
    fn scroll_sideways_to(&mut self, x: f32, cx: &mut Context<Self>) {
        let x = x.clamp(0., self.sideways_most(cx)).round();
        if (x - self.h_off).abs() >= 0.5 {
            self.h_off = x;
            cx.notify();
        }
    }

    /// Width the visible Details columns after Name take together.
    fn used_width(&self, cx: &App) -> f32 {
        let vis = self.visible_cols(cx);
        let w = self.col_widths(cx);
        let mut used = 0.;
        for (on, width) in [(vis.modified, w[0]), (vis.modified_age, w[AGE_COL]), (vis.created, w[1]), (vis.size, w[3]), (vis.tags, w[4]), (vis.git, w[5]), (vis.sync, w[6])] {
            if on {
                used += width;
            }
        }
        if vis.kind {
            used += f32::from(self.type_col_w(cx));
        }
        used += self.props_used_width(cx);
        for (i, on) in vis.commit.iter().enumerate() {
            if *on {
                used += w[7 + i];
            }
        }
        used
    }

    /// The Details list's sideways scrollbar, under the columns after Name, while they do not all fit (issues 342, 372). Its thumb is
    /// dragged; a click on the track puts the thumb's middle there. As the folder tree's (`sidebar_tree::tree_sideways_bar`).
    fn sideways_bar(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        use crate::workspace::sidebar_tree::{BAR_H, bar_thumb};
        let (used, shown) = self.sideways_room(cx);
        let most = (used - shown).max(0.);
        if most < 1. {
            return None;
        }
        let (start, share) = bar_thumb(self.h_off.clamp(0., most), most, shown);
        let (track, grab) = (self.hbar_track.clone(), self.hbar_grab.clone());
        let probe = canvas(
            {
                let track = track.clone();
                move |b, _, _| track.set((f32::from(b.origin.x), f32::from(b.size.width)))
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        let (thumb, thumb_hover) = (p.text_tertiary.opacity(0.55), p.text_secondary.opacity(0.8));
        let thumb_el = div()
            .id("list-sideways-thumb")
            .group("list-sideways-thumb")
            .absolute()
            .top_0()
            .h_full()
            .left(relative(start))
            .w(relative(share))
            .flex()
            .items_center()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_drag(SidewaysDrag, move |_, at: Point<Pixels>, _, cx| {
                grab.set(f32::from(at.x));
                cx.new(|_| ColumnGhost)
            })
            .child(div().w_full().h(px(4.)).rounded_full().bg(thumb).group_hover("list-sideways-thumb", move |s| s.h(px(6.)).bg(thumb_hover)));
        Some(
            div()
                .id("list-sideways-bar")
                .absolute()
                .left(px(10. + self.name_now(cx)))
                .right(px(10. + self.gutter()))
                .bottom_0()
                .h(px(BAR_H))
                .occlude()
                .child(probe)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        let (left, wide) = track.get();
                        if wide > 1. {
                            let at = f32::from(ev.position.x) - left - wide * share / 2.;
                            this.slide_sideways_bar(at, wide, cx);
                        }
                    }),
                )
                .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<SidewaysDrag>, _, cx| {
                    let (left, wide) = (f32::from(ev.bounds.origin.x), f32::from(ev.bounds.size.width));
                    let at = f32::from(ev.event.position.x) - left - this.hbar_grab.get();
                    this.slide_sideways_bar(at, wide, cx);
                }))
                .child(thumb_el)
                .into_any_element(),
        )
    }

    /// The bar's thumb was put `left` pixels into its track `track` wide: the columns go there.
    fn slide_sideways_bar(&mut self, left: f32, track: f32, cx: &mut Context<Self>) {
        let (used, shown) = self.sideways_room(cx);
        let most = (used - shown).max(0.);
        let to = crate::workspace::sidebar_tree::bar_slide(left, track, most, shown);
        self.scroll_sideways_to(to, cx);
    }

    /// Width the visible Details columns leave unused (what [`Self::visible_cols`] still had free).
    fn spare_width(&self, cx: &App) -> f32 {
        let vis = self.visible_cols(cx);
        let w = self.col_widths(cx);
        let mut used = 0.;
        for (on, width) in [(vis.modified, w[0]), (vis.modified_age, w[AGE_COL]), (vis.created, w[1]), (vis.size, w[3]), (vis.tags, w[4]), (vis.git, w[5]), (vis.sync, w[6])] {
            if on {
                used += width;
            }
        }
        if vis.kind {
            used += f32::from(self.type_col_w(cx));
        }
        used += self.props_used_width(cx);
        for (i, on) in vis.commit.iter().enumerate() {
            if *on {
                used += w[7 + i];
            }
        }
        (f32::from(self.content_width) - self.name_fixed(cx).unwrap_or(180.) - 24. - self.gutter() - used).max(0.)
    }

    fn render_header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let drawn = self.drawn_widths(cx);
        let (w, cut) = (drawn.cols, drawn.cut);
        let search = self.is_search();
        // The drag handle on a column's RIGHT edge sizes that column and moves the ones after it, as in Explorer (issue 135: "Dragging
        // will adjust the width of the left column, while moving the ones to the right together. Double-clicking will auto adjust the
        // left column width"). The Name column has one too (`NAME_COL`).
        // (inside the column, with the line at its edge: the part of a handle that reached into the next column lay under that
        // column's header, which takes the press)
        let handle = |ix: usize, cx: &mut Context<Self>| {
            div()
                .id(("col-resize", ix))
                .when(cut == Some(ix), |d| d.invisible())
                .absolute()
                .right_0()
                .top_0()
                .h_full()
                .w(px(8.))
                .flex()
                .justify_end()
                .cursor_col_resize()
                .child(div().w(px(1.)).h_full().bg(p.divider))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        if ev.click_count >= 2 {
                            // a double click on the edge fits the column to its content (as Explorer does)
                            if ix == NAME_COL {
                                this.fit_name_col(window, cx);
                            } else {
                                this.reset_col_width(ix, window, cx);
                            }
                            return;
                        }
                        // from the first drag on, the Name column keeps its width and the columns stand from the left: a column that
                        // grows then pushes the ones after it instead of eating into the names
                        let name = this.name_now(cx).round();
                        if this.name_fixed(cx).is_none() {
                            this.name_live = Some(name);
                        }
                        let cur = if ix == NAME_COL {
                            name
                        } else if ix == LOCATION_COL {
                            f32::from(this.type_col_w(cx))
                        } else {
                            this.col_widths(cx)[ix]
                        };
                        this.drag_room = (name, this.spare_width(cx));
                        this.col_drag = Some((ix, f32::from(ev.position.x), cur));
                    }),
                )
                .on_drag(ColumnResize, |_, _, _, cx| cx.new(|_| ColumnGhost))
        };
        let vis = self.visible_cols(cx);
        let (show_tags, show_git, show_sync) = (vis.tags, vis.git, vis.sync);
        // columns that don't sort: plain label + resize handle
        let plain = |id: &'static str, label: &'static str, width: f32| {
            h_flex()
                .id(id)
                .h_full()
                .px_2()
                .items_center()
                .w(px(width))
                .flex_shrink_0()
                .overflow_hidden()
                .text_color(p.text_secondary)
                .child(div().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(label))
                .relative()
        };
        let col = |id: &'static str, label: &'static str, key: SortKey, w: Option<Pixels>, right: bool, cx: &mut Context<Self>| {
            let place = self.header_sort_place(key);
            let active = place.is_some();
            let mut d = h_flex()
                .id(id)
                .h_full()
                .when(cx.global::<crate::settings::Settings>().windows_file_explorer_theme, |d| d.pl(px(4.)).pr_2().gap_1())
                .when(!cx.global::<crate::settings::Settings>().windows_file_explorer_theme, |d| d.px_2().gap_2())
                .items_center()
                // Square, so the hover fills the cell to its edges.
                .cursor_pointer()
                .hover(|s| s.bg(p.hover))
                .text_color(if active { p.text } else { p.text_secondary })
                .when(right, |d| d.justify_end())
                .overflow_hidden()
                .child(div().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(label))
                .when_some(place, |d, place| d.child(self.sort_mark(place, p)))
                // (Shift: one more column in the sort, or flips the direction of one that is)
                .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                    if ev.modifiers().shift { this.set_sort_added(key, cx) } else { this.set_sort(key, cx) }
                }));
            d = match w {
                Some(w) => d.w(w).flex_shrink_0(),
                None => d.flex_1().min_w(px(120.)),
            };
            d
        };
        h_flex()
            .h(px(if cx.global::<crate::settings::Settings>().windows_file_explorer_theme { 32. } else { 30. }))
            .pl(px(10.))
            .pr(px(10. + self.gutter()))
            .overflow_hidden()
            .text_xs()
            .border_b_1()
            .border_color(p.divider)
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<ColumnResize>, _, cx| {
                let Some((ix, sx, sw)) = this.col_drag else { return };
                let dx = f32::from(e.event.position.x) - sx;
                // The columns after Name scroll sideways (issues 342, 372): a column may grow past the pane's edge, and the Name column
                // may take the pane up to a strip of the others. Nothing is hidden any more for being too wide.
                if ix == NAME_COL {
                    let most = f32::from(this.content_width) - 20. - this.gutter() - 60.;
                    this.name_live = Some((sw + dx).clamp(120., most.max(120.)).round());
                } else if ix == LOCATION_COL {
                    this.location_live = Some((sw + dx).clamp(70., 1000.).round());
                    this.col_dragged |= 1 << ix;
                } else {
                    let mut w = this.col_widths(cx);
                    w[ix] = (sw + dx).clamp(70., 1000.).round();
                    this.col_live = Some(w);
                    this.col_dragged |= 1 << ix;
                }
                this.schedule_col_save(cx);
                cx.notify();
            }))
            .on_drag_move(cx.listener(|this, e: &DragMoveEvent<prop_cols::PropResize>, _, cx| this.props_drag_move(e, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.show_header_menu(ev.position, window, cx)))
            .child(
                col("h-name", t!("Ad"), SortKey::Name, self.name_fixed(cx).map(px), false, cx)
                    .when(self.name_fixed(cx).is_none(), |d| d.min_w(px(180.)))
                    .when(cx.global::<crate::settings::Settings>().windows_file_explorer_theme, |d| d.pl(px(38.)))
                    .relative()
                    .child(handle(NAME_COL, cx)),
            )
            // the columns after Name: clipped to what the pane shows and scrolled sideways as the rows are (issues 342, 372)
            .child(div().h_full().flex().flex_shrink(1.).min_w_0().overflow_hidden().child(h_flex().h_full().flex_shrink_0().relative().left(px(-self.h_off))
            .children({
                // in the order the user dragged them to; a header is picked up and dropped on another one to take its place
                let mut cells: Vec<(ColKey, Stateful<Div>)> = Vec::new();
                if show_tags {
                    cells.push((ColKey::Tags, self.sortx_header("h-tags", t!("Dosya etiketi"), w[4], SortKey::Tag, p, cx).child(handle(4, cx))));
                }
                if show_git {
                    cells.push((ColKey::Git, plain("h-git", t!("Git durumu"), w[5]).child(handle(5, cx))));
                }
                if show_sync {
                    cells.push((ColKey::Sync, self.sortx_header("h-sync", t!("Eşitleme durumu"), w[6], SortKey::Sync, p, cx).child(handle(6, cx))));
                }
                for (i, (id, label)) in [("h-gmsg", t!("Son commit mesajı")), ("h-gauth", t!("Commit yazarı")), ("h-gdate", t!("Commit tarihi")), ("h-ghash", t!("Commit hash"))].into_iter().enumerate() {
                    if vis.commit[i] {
                        cells.push((ColKey::commit(i), plain(id, label, w[7 + i]).child(handle(7 + i, cx))));
                    }
                }
                if vis.modified_age {
                    cells.push((ColKey::ModifiedAge, col("h-age", t!("Dosya yaşı"), SortKey::Modified, Some(px(w[AGE_COL])), false, cx).justify_center().relative().child(handle(AGE_COL, cx))));
                }
                if vis.modified {
                    cells.push((ColKey::Modified, col("h-mod", t!("Değiştirme tarihi"), SortKey::Modified, Some(px(w[0])), false, cx).relative().child(handle(0, cx))));
                }
                if vis.created {
                    cells.push((ColKey::Created, col("h-created", t!("Oluşturma tarihi"), SortKey::Created, Some(px(w[1])), false, cx).relative().child(handle(1, cx))));
                }
                if vis.kind {
                    // (in results from several folders this column is the folder, and it sorts by it)
                    let c = col("h-type", if search { t!("Konum") } else { t!("Tür") }, if search { SortKey::Path } else { SortKey::Type }, Some(drawn.kind), false, cx).relative();
                    // (the Location column had no handle at all, so it alone could not be resized: issue 2417)
                    cells.push((ColKey::Kind, c.child(handle(if search { LOCATION_COL } else { 2 }, cx))));
                }
                if vis.size {
                    let right = !cx.global::<crate::settings::Settings>().windows_file_explorer_theme;
                    cells.push((ColKey::Size, col("h-size", t!("Boyut"), SortKey::Size, Some(px(w[3])), right, cx).relative().child(handle(3, cx))));
                }
                let accent = p.accent;
                let cells: Vec<(ColKey, AnyElement)> = cells
                    .into_iter()
                    .map(|(key, cell)| {
                        let cell = cell
                            .on_drag(ColumnMove(key), |_, _, _, cx| cx.new(|_| ColumnGhost))
                            .drag_over::<ColumnMove>(move |s, _, _, _| s.border_l_2().border_color(accent))
                            .on_drop(cx.listener(move |this, m: &ColumnMove, _, cx| this.move_column(m.0, key, cx)));
                        (key, cell.into_any_element())
                    })
                    .collect();
                in_col_order(&col_order(&self.col_prefs(cx).order), cells)
            })
            .children(self.props_header_cells(p, cx))))
            // (the room left over, once the Name column has a width of its own)
            .when(self.name_fixed(cx).is_some(), |d| d.child(div().flex_1()))
    }

    /// A header dropped on another: the dragged column takes that one's place, and the order is kept in Settings.
    /// The Details columns shown here: the folder's own when it was given some in it (Settings › Layout › the same layout in all
    /// folders off; issue 755), else those of Settings.
    pub(crate) fn col_prefs<'a>(&'a self, cx: &'a App) -> &'a crate::settings::ColumnPrefs {
        let s = cx.global::<crate::settings::Settings>();
        // with one layout everywhere a tab that was open before that was switched on still held its folder's own columns: a column
        // moved there changed Settings' layout, which this tab never drew (Discord, 2026-12-21: "with multiple tabs open it doesn't
        // follow")
        if s.sync_layout {
            return &s.columns;
        }
        self.own_cols.as_ref().unwrap_or(&s.columns)
    }

    /// Settings changed which columns are on. A folder that only resized its columns follows it at once (issue 4053).
    fn follow_settings_columns(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &mut self.own_cols {
            c.follow_settings(&cx.global::<crate::settings::Settings>().columns);
        }
    }

    /// Changes the Details columns: with each folder keeping its own layout, those of this folder (from Settings' the first time);
    /// with one layout everywhere, or where the place is not a folder (a search, a tag), those of Settings. A resize keeps
    /// only the widths for the folder. Which columns are on follows Settings until the folder chooses them itself.
    pub(crate) fn update_cols(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::settings::ColumnPrefs)) {
        let own = (!cx.global::<crate::settings::Settings>().sync_layout).then(|| own_layout_key(self.location())).flatten();
        match own {
            Some(dir) => {
                let before = self.col_prefs(cx).clone();
                let mut c = before.clone();
                f(&mut c);
                c.note_folder_choice(&before);
                crate::layouts::set_columns(&dir, c.clone(), cx);
                self.own_cols = Some(c);
            }
            None => crate::settings::update(cx, |s| f(&mut s.columns)),
        }
        cx.notify();
    }

    fn move_column(&mut self, from: ColKey, to: ColKey, cx: &mut Context<Self>) {
        if from == to {
            return;
        }
        let order = col_moved(&col_order(&self.col_prefs(cx).order), from, to);
        self.update_cols(cx, |c| c.order = order.iter().map(|k| k.name().to_string()).collect());
        cx.notify();
    }

    fn store_col_width(c: &mut crate::settings::ColumnPrefs, ix: usize, width: u16) {
        match ix {
            0..=3 => c.widths[ix] = width,
            4..=6 => c.extra_widths[ix - 4] = width,
            AGE_COL => c.modified_age_width = width,
            _ => c.git_widths[(ix - 7).min(3)] = width,
        }
    }

    /// A double click on the Name column's right edge: as wide as the longest name shown (its icon and padding included), within the
    /// room there is; the other columns keep their widths.
    fn fit_name_col(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.col_drag = None;
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        // (the longest names by their letters: measuring every one of 100 000 would hold the frame)
        let mut names: Vec<&str> = self.visible.iter().filter_map(|&i| self.entries.get(i as usize)).map(|e| e.name.as_ref()).collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        let widest = names
            .iter()
            .take(400)
            .map(|n| f32::from(window.text_system().layout_line(*n, size, &[style.to_run(n.len())], None).width))
            .fold(0., f32::max);
        let checkbox = if cx.global::<crate::settings::Settings>().show_checkboxes { 24. } else { 0. };
        // icon 16 + gap 8 + the cell's padding 16, and a little air
        let want = (widest + 16. + 8. + 16. + checkbox + 12.).round();
        let most = f32::from(self.content_width) - 20. - self.gutter() - 60.;
        let w = want.clamp(120., most.max(120.));
        self.name_live = None;
        self.update_cols(cx, |c| c.name_width = w as u16);
        cx.notify();
    }

    /// The Location column fitted to the folder paths shown (issue 3738): resetting it to the automatic share of the free width
    /// never fitted its content, because that share is not measured from the paths and the column is not in the measured set the
    /// other columns use (`auto_cols.rs`).
    fn fit_location_col(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.col_drag = None;
        self.location_live = None;
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        // (the longest paths by their letters: measuring every one of 100 000 would hold the frame, as in `fit_name_col`)
        let mut paths: Vec<String> = self.visible.iter().filter_map(|&i| self.parent_of(i)).map(|d| d.to_string_lossy().into_owned()).collect();
        // the header word itself must stay whole when every path shown is short
        paths.push(t!("Konum").to_string());
        paths.sort();
        paths.dedup();
        paths.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        let widest = paths
            .iter()
            .take(400)
            .map(|n| f32::from(window.text_system().layout_line(n.as_str(), size, &[style.to_run(n.len())], None).width))
            .fold(0., f32::max);
        self.update_cols(cx, |c| c.location_width = location_fit_width(widest));
        cx.notify();
    }

    /// Every column fitted at once (discussion 906, "Size all columns to fit", as Explorer's header menu has it): the Name column to
    /// the longest name, the Location column to the longest folder path, the others to their stock width, which for most of them is
    /// "as wide as the content" (`auto_cols.rs`).
    fn fit_all_cols(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.col_live = None;
        self.location_live = None;
        self.col_dragged = 0;
        self.col_save_gen += 1;
        let search = self.is_search();
        let d = crate::settings::ColumnPrefs::default();
        self.update_cols(cx, |c| {
            c.widths = d.widths;
            c.extra_widths = d.extra_widths;
            c.git_widths = d.git_widths;
            if !search {
                c.location_width = d.location_width;
            }
            c.modified_age_width = d.modified_age_width;
        });
        self.fit_name_col(window, cx);
        if search {
            self.fit_location_col(window, cx);
        }
    }

    /// The column at `ix` gets its stock width again, which for most columns means "as wide as its content" (`auto_cols.rs`). The
    /// Location column is measured from the folder paths shown instead (issue 3738).
    fn reset_col_width(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.col_drag = None;
        self.col_live = None;
        self.col_dragged = 0;
        self.col_save_gen += 1;
        if ix == LOCATION_COL {
            if self.is_search() {
                self.fit_location_col(window, cx);
            } else {
                // back to sharing the free width with the Name column
                self.location_live = None;
                self.update_cols(cx, |c| c.location_width = 0);
                cx.notify();
            }
            return;
        }
        let d = crate::settings::ColumnPrefs::default();
        let stock = match ix {
            0..=3 => d.widths[ix],
            4..=6 => d.extra_widths[ix - 4],
            AGE_COL => d.modified_age_width,
            _ => d.git_widths[(ix - 7).min(3)],
        };
        self.update_cols(cx, |c| Self::store_col_width(c, ix, stock));
        cx.notify();
    }

    /// Writes dragged column widths to Settings once the drag pauses (a save per move would
    /// rewrite settings.toml dozens of times a second).
    fn schedule_col_save(&mut self, cx: &mut Context<Self>) {
        self.col_save_gen += 1;
        let generation = self.col_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
            let _ = this.update(cx, |v, cx| {
                if v.col_save_gen != generation {
                    return;
                }
                if let Some(n) = v.name_live.take() {
                    v.col_drag = None;
                    v.update_cols(cx, |c| c.name_width = n.round().clamp(120., 4000.) as u16);
                }
                if let Some(n) = v.location_live.take() {
                    v.col_drag = None;
                    v.col_dragged &= !(1 << LOCATION_COL);
                    v.update_cols(cx, |c| c.location_width = n.round().clamp(70., 1000.) as u16);
                }
                if let Some(w) = v.col_live.take() {
                    v.col_drag = None;
                    // only the columns that were dragged: the live widths of the others are measured ones, and storing them would
                    // end their being automatic
                    let dragged = std::mem::take(&mut v.col_dragged);
                    v.update_cols(cx, |c| {
                        for ix in (0..w.len()).filter(|ix| dragged & (1 << ix) != 0) {
                            Self::store_col_width(c, ix, auto_cols::kept(ix, w[ix]));
                        }
                    });
                }
            });
        })
        .detach();
    }

    // Use the clipped label and icon as laid out, including font, scaling and hidden extensions (#2784).
    fn name_target(d: Div, vi: usize, ei: u32, icon: bool, hover: bool, hand: bool, cx: &Context<Self>) -> AnyElement {
        let view = cx.entity();
        d.relative().child(canvas(move |mut bounds, _, cx| {
            view.update(cx, |this, _| {
                bounds.origin = this.content_point(bounds.origin);
                let targets = this.name_targets.entry(ei).or_default();
                if icon { targets.icon = Some(bounds); } else { targets.label = Some(bounds); }
            });
        }, |_, _, _, _| {}).absolute().inset_0().size_full())
        .id((if icon { "details-icon" } else { "details-label" }, vi))
        .when(hand, |d| d.cursor_pointer())
        .when(hover, |d| d.on_hover(cx.listener(move |this, on: &bool, _, cx| this.hover_row(vi, *on, cx))))
        .into_any_element()
    }

    fn hits_name(&self, ei: u32, pos: Point<Pixels>) -> bool {
        let at = self.content_point(pos);
        self.name_targets.get(&ei).is_some_and(|t| t.touches(Bounds::from_corners(at, at)))
    }

    fn render_rows(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        // `uniform_list` asks for the first row twice at every frame (in its layout and again in its prepaint) only to learn how tall a
        // row is, and each time the row was built whole and laid out. Every row, and every group heading, is `row_h` high, so a bare
        // box of that height answers the question. Only when the list is known to be tall enough for more than one row, so that a row
        // asked for alone is never one that has to be seen.
        let total = if self.grouped() { self.rows.len() } else { self.visible.len() };
        if range.len() == 1 && range.start == 0 && total > 1 {
            let row_h = self.row_h();
            if self.scroll.0.borrow().base_handle.bounds().size.height >= row_h * 2. {
                return vec![div().h(row_h).w_full().into_any_element()];
            }
        }
        let p = Palette::for_window(window);
        // the items a copy or a move is still writing here (a folder copied in shows up before its files are all in)
        let arriving = self.location().path().map(crate::status_center::arriving_names_in).unwrap_or_default();
        let list_text = crate::settings::list_text_px(window);
        let search_mode = self.is_search();
        let prefs = cx.global::<crate::settings::Settings>();
        let ext = ExtDisplay::from_settings(prefs);
        let renamed = self.renamed.clone();
        let checkboxes = prefs.show_checkboxes;
        let hover_select = prefs.select_on_hover;
        let names_only = prefs.details_name_only;
        // Keep rows that scrolled out of view until the selection box is released (#2784).
        if self.marquee.is_none() {
            self.name_targets.clear();
        }
        let alternating = prefs.alternating_rows;
        let single_click = prefs.single_click;
        // (see render_col_rows)
        let a11y = window.is_a11y_active();
        // (with the style "column" the age has a column of its own and the rows stay plain)
        let heat_now = (prefs.heatmap && !heat_column(prefs)).then(now_ms);
        // folders inside an archive have no size of their own to measure
        let measurable = !self.location().path().is_some_and(crate::archive_view::is_browsable_path);
        let folder_sizes = self.folder_sizes_here(cx) || prefs.folder_sizes_everything;
        let on_disk = prefs.folder_size_on_disk;
        let vis = self.visible_cols(cx);
        let show_date = vis.modified;
        let age_now = vis.modified_age.then(now_ms);
        let show_created = vis.created;
        let show_type = vis.kind;
        let show_size = vis.size;
        let drawn = self.drawn_widths(cx);
        let (type_w, cw) = (drawn.kind, drawn.cols);
        let name_w = self.name_fixed(cx);
        let h_off = self.h_off;
        let grouped = self.grouped();
        let row_h = self.row_h();
        // The age badge is a small box of one width for every age (as One Commander has it), a few pixels shorter than the row,
        // wide enough for "10 min" with the edge it has on glass.
        let age_badge_h = (f32::from(row_h) - 4.).min(22.);
        let age_badge_text = px(f32::from(list_text).min(age_badge_h - 4.));
        let age_badge_w = px((f32::from(age_badge_text) * 4.2).max(56.));
        let (col_tags, col_git, col_sync) = (vis.tags, vis.git, vis.sync);
        // columns for Windows properties: None (and nothing else below runs) when the user has added none
        let prop_ctx = self.props_row_ctx(cx);
        // the marks of a compared split tab (Shift+F2)
        let compare_marks = self.compare_marks(cx);
        let mut shown: Option<(usize, usize)> = None;
        let mut out = Vec::with_capacity(range.len());
        for r in range {
            let vi = if grouped {
                match self.rows.get(r).cloned() {
                    Some(Row::Item(vi)) => vi,
                    Some(Row::Header(label, n)) => {
                        let key = label.to_string();
                        out.push(
                            h_flex()
                                .id(("grp", r))
                                .w_full()
                                .h(row_h)
                                .px_2()
                                .pt_2()
                                .gap_2()
                                .items_center()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .hover(|s| s.text_color(p.text))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| this.select_group(&key, cx)))
                                .child(self.group_arrow(&label, cx))
                                .child(crate::i18n::td(&label))
                                .child(div().text_color(p.text_tertiary).child(format!("{n}")))
                                .child(div().flex_1().h(px(1.)).bg(p.divider))
                                .into_any_element(),
                        );
                        continue;
                    }
                    None => break,
                }
            } else {
                r
            };
            let Some(&ei) = self.visible.get(vi) else { break };
            let prop_cells = match &prop_ctx {
                Some(c) => {
                    shown = Some(shown.map_or((vi, vi), |(a, b)| (a.min(vi), b.max(vi))));
                    self.props_cells(c, ei, &p, cx)
                }
                None => Vec::new(),
            };
            // Folder sizes: every visible one with Settings → "Calculate folder sizes", otherwise
            // only those clicked ("Boyutu hesapla"); measured in the background.
            let dir_path = (show_size && measurable && self.entries[ei as usize].is_dir()).then(|| self.path_of(ei)).flatten();
            let dir_size: Option<String> = dir_path.clone().and_then(|p| {
                if folder_sizes {
                    self.folder_size(p, cx).shown(on_disk)
                } else {
                    self.folder_sizes.get(&p).and_then(|s| s.shown(on_disk))
                }
            });
            let calc_link = dir_path.filter(|_| dir_size.is_none());
            let e = &self.entries[ei as usize];
            let selected = self.selected.contains(&ei);
            let heat = heat_now.and_then(|now| entry_heat(e, now, p.dark));
            // (the rows next to it that are selected too: the pill joins them)
            let sel_above = selected && vi > 0 && self.visible.get(vi - 1).is_some_and(|e| self.selected.contains(e));
            let sel_below = selected && self.visible.get(vi + 1).is_some_and(|e| self.selected.contains(e));
            let is_cursor = self.cursor == Some(vi);
            let parent = self.parent_of(ei).map(|d| d.to_path_buf());
            let cat = parent.as_deref().map_or_else(|| icons::category(e), |d| self.images.update(cx, |c, cx| c.entry_category(d, e, cx)));
            // (hidden, a cloud file not on this PC, or cut: issue 201)
            let dim = e.is_hidden() || e.is_cloud_placeholder() || (crate::cut_marks::any() && self.path_of(ei).is_some_and(|p| crate::cut_marks::is_cut(&p)));
            let name: SharedString = crate::rtl::display_text(&self.row_label(e, ext, renamed.as_ref())).into();
            // a folder's row shows what is in it (Settings › "Show thumbnails"), a file's its icon
            let previews = cx.global::<crate::settings::Settings>().show_thumbnails;
            let shell_icon = parent.and_then(|d| self.images.update(cx, |c, cx| c.row_picture(&d, e, previews, cx)));
            let overlay = self.overlay_of(ei, px(16.), cx);
            let e = &self.entries[ei as usize];
            let git_state = self.git.as_ref().and_then(|g| rf_win::git::state_for_child(g, self.parent_of(ei)?, &e.name));
            let git_cell = col_git.then(|| {
                let (label, color) = match git_state {
                    Some(st) => (git_label(st), git_style(st).1),
                    None => ("", p.text_secondary),
                };
                div().w(px(cw[5])).flex_shrink_0().px_2().flex().text_color(color).whitespace_nowrap().overflow_hidden().text_ellipsis().child(Self::held_text(label, cx))
            });
            let git_badge = (!col_git).then_some(()).and(self.git.as_ref()).and_then(|g| {
                let dir = self.parent_of(ei)?;
                let st = rf_win::git::state_for_child(g, dir, &e.name)?;
                let (letter, color) = git_style(st);
                Some(
                    div()
                        .flex_shrink_0()
                        .px_1()
                        .rounded(px(3.))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(letter),
                )
            });
            // commit columns: only for the current folder's own children
            let commit = vis
                .commit
                .iter()
                .any(|&b| b)
                .then_some(self.git_commits.as_ref())
                .flatten()
                .filter(|_| self.parent_of(ei) == self.location().path())
                .and_then(|m| m.get(&*e.name));
            let commit_cells: Vec<(ColKey, AnyElement)> = (0..4)
                .filter(|&i| vis.commit[i])
                .map(|i| {
                    let text: String = match (i, commit) {
                        (_, None) => String::new(),
                        (0, Some(c)) => c.message.clone(),
                        (1, Some(c)) => c.author.clone(),
                        (2, Some(c)) => format::datetime(c.time_ms),
                        (_, Some(c)) => c.sha.clone(),
                    };
                    let cell = div()
                        .w(px(cw[7 + i]))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .text_color(p.text_secondary)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(Self::held_text(text, cx))
                        .into_any_element();
                    (ColKey::commit(i), cell)
                })
                .collect();
            let tag_cell = col_tags.then(|| {
                let store = &cx.global::<crate::tags::Tags>().0;
                let ids: Vec<u32> = self.path_of(ei).map(|path| store.tags_of(&path).to_vec()).unwrap_or_default();
                let mut cell = h_flex().w(px(cw[4])).flex_shrink_0().px_2().gap_1().items_center().overflow_hidden().text_color(p.text_secondary);
                for (i, id) in ids.iter().enumerate() {
                    if let Some(d) = store.def(*id) {
                        cell = cell.child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(crate::tags::color(d.color)));
                        if i == 0 {
                            cell = cell.child(Self::held_text(crate::i18n::td(&d.name), cx));
                        }
                    }
                }
                cell
            });
            let tag_dots = (!col_tags).then_some(()).and(self.path_of(ei)).and_then(|path| {
                let store = &cx.global::<crate::tags::Tags>().0;
                let ids = store.tags_of(&path);
                (!ids.is_empty()).then(|| {
                    let mut row = h_flex().gap_0p5().flex_shrink_0();
                    for id in ids {
                        if let Some(d) = store.def(*id) {
                            row = row.child(div().size(px(8.)).rounded_full().bg(crate::tags::color(d.color)));
                        }
                    }
                    row
                })
            });
            // OneDrive & co. (Files' sync status): online-only = cloud, always kept here = check.
            // A plain local item beside a sync folder has no sync state and the cell stays blank
            // (issue 2613). Only an item the listing marked with the Cloud Files tag counts as
            // available here (issue 1719).
            let sync_cell = col_sync.then(|| {
                // (the same states as the sort by this column: the pinned attribute counts only on an item with the Cloud Files tag,
                // issue 3437)
                use rf_core::sortkeys::{SYNC_ALWAYS_HERE, SYNC_AVAILABLE, SYNC_ONLINE_ONLY, sync_rank};
                let state = match sync_rank(e) {
                    SYNC_ONLINE_ONLY => Some((L::Cloud, p.accent, t!("Yalnızca çevrimiçi"))),
                    SYNC_ALWAYS_HERE => Some((L::CircleCheck, gpui_kit::rgb(0x2EA043).into(), t!("Her zaman bu cihazda"))),
                    SYNC_AVAILABLE => Some((L::CircleCheck, p.text_tertiary, t!("Bu cihazda kullanılabilir"))),
                    _ => None,
                };
                h_flex()
                    .w(px(cw[6]))
                    .flex_shrink_0()
                    .px_2()
                    .gap_1()
                    .items_center()
                    .overflow_hidden()
                    .text_color(p.text_secondary)
                    .children(state.map(|(ic, color, _)| Icon::new(ic).size(px(14.)).text_color(color)))
                    .children(state.map(|(_, _, label)| Self::held_text(label, cx)))
            });
            let cloud_badge = if col_sync { None } else {
                use rf_core::sortkeys::{SYNC_ALWAYS_HERE, SYNC_ONLINE_ONLY, sync_rank};
                let (icon, color, tip) = match sync_rank(e) {
                    SYNC_ONLINE_ONLY => (Some(L::Cloud), p.accent, t!("Yalnızca çevrimiçi")),
                    SYNC_ALWAYS_HERE => (Some(L::CircleCheck), gpui_kit::rgb(0x2EA043).into(), t!("Her zaman bu cihazda")),
                    _ => (None, p.text, ""),
                };
                icon.map(|ic| {
                    div()
                        .id(("cloud", vi))
                        .flex_shrink_0()
                        .px_1()
                        .child(Icon::new(ic).size(px(14.)).text_color(color))
                        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip).build(w, cx))
                })
            };
            let rename_input = self.renaming.as_ref().filter(|(i, _)| *i == ei).map(|(_, inp)| inp.clone());
            let renaming_row = rename_input.is_some();
            let hand = hand_cursor(single_click, e.is_dir());
            let name_el: AnyElement = match rename_input {
                // the box grows to the left (border + padding) so the text keeps its place
                Some(inp) => inp.capture_rtl_actions(div())
                    .capture_key_down({
                        let input = inp.clone();
                        cx.listener(move |_, ev: &KeyDownEvent, _, cx| input.handle_rtl_key_down(ev, cx))
                    })
                    .flex_1()
                    // (as tall as the row at the tightest size)
                    .h(row_h.min(px(24.)))
                    .ml(px(-RENAME_INSET))
                    .mr(px(-(RENAME_INSET + 2.)))
                    .px(px(RENAME_INSET - 1.))
                    .rounded(px(4.))
                    .bg(p.card_bg)
                    .border_1()
                    .border_color(p.accent)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // several items renamed at once: the right button inserts a number or a date (issue 435)
                    // (in the capture phase: the text box takes the right button itself; opened on the release, as the list's own menu is)
                    .capture_any_mouse_down(cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                        }
                    }))
                    .capture_any_mouse_up(cx.listener(|this, ev: &MouseUpEvent, window, cx| {
                        if this.multi.is_some() && ev.button == MouseButton::Right {
                            cx.stop_propagation();
                            this.multi_rename_menu(window, cx);
                        }
                    }))
                    // a press anywhere else applies the new name, as in Explorer (issue 180)
                    .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| this.commit_rename_if_open(window, cx)))
                    // (the label's size: the kit's small box writes 14 px, and with File Explorer's measures the name is 12, so it
                    // grew while it was being renamed)
                    .child(inp.render_single(Some(list_text), px(RENAME_TEXT_LIFT), false, false))
                    .into_any_element(),
                None => {
                    let plain = div()
                        .min_w_0()
                        .flex_shrink(1.)
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .when(dim, |d| d.opacity(0.6))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.name_hit = true))
                        .child(name.clone());
                    let plain = if names_only {
                        Self::name_target(plain, vi, ei, false, hover_select, hand, cx)
                    } else { plain.into_any_element() };
                    if arriving.iter().any(|n| n.eq_ignore_ascii_case(&e.name)) {
                        // still being written into: an arrow that breathes beside the name, until the transfer is over
                        h_flex()
                            .min_w_0()
                            .flex_shrink(1.)
                            .gap_1p5()
                            .items_center()
                            .child(plain)
                            .child(
                                Icon::new(L::ArrowDownToLine).size(px(14.)).text_color(p.accent).flex_shrink_0().with_animation(
                                    ("arriving", vi),
                                    Animation::new(std::time::Duration::from_millis(1200)).repeat(),
                                    |icon, t| icon.opacity(0.35 + 0.65 * (1. - (2. * t - 1.).abs())),
                                ),
                            )
                            .into_any_element()
                    } else {
                        plain
                    }
                }
            };
            let row = h_flex()
                .id(("row", vi))
                // For a screen reader the list is a ListBox and a row a ListBoxOption (UI Automation: List and ListItem, with the
                // selection pattern, as Explorer's own list): the name is the row's label, what it is, its size and date follow as
                // its description, and the row with the keyboard focus is the active descendant, so an arrow key is announced.
                // (A DataGrid would read every cell of the row on every move; the columns are only a layout of the same item.)
                .role(Role::ListBoxOption)
                .aria_label(name.clone())
                .when(a11y, |d| d.aria_description(a11y_item_description(e, dir_size.as_deref())))
                .aria_selected(selected)
                .when(is_cursor, |d| d.aria_active_descendant())
                .group("rowgrp")
                .h(row_h)
                // With a Name column of a set width (the Explorer look, or a width the user dragged) the row ends where its columns
                // end, as in Explorer: what is right of them is the list's empty space, where a double click goes up and a press
                // draws a selection box. It ran the list's whole width, and with few columns there was almost no empty space left
                // to press (issue 239).
                .map(|d| if name_w.is_some() { d.self_start().max_w_full() } else { d.w_full() })
                .px(px(4.))
                .rounded(theme::RADIUS_SM)
                .items_center()
                .text_size(list_text)
                .relative()
                .when(!names_only && hand, |d| d.cursor_pointer())
                .when(selected, |d| d.bg(p.selection).child(theme::selection_pill_joined(&p, sel_above, sel_below)))
                // Settings → "Alternating row colors": by the visible index, which counts the rows as they are drawn (folded groups'
                // rows are not in it), so the shading does not move when the list scrolls
                // (any hovered row takes the stripe's hover: the plain hover was the stripe's own shade, a hovered plain row looked
                // like a striped one)
                .when(!selected && alternating && vi % 2 == 1, |d| d.bg(p.stripe()))
                // the "Recent changes heatmap" (Sort and group menu): over the stripe, under the hover
                .when_some(heat.filter(|_| !selected), |d, h| d.bg(h))
                .when(!selected, |d| d.hover(|s| s.bg(if alternating { p.stripe_hover() } else { p.hover })))
                // the focused one of several: an outline laid over the row, not a border of it, which moved the row's content and its
                // pill a pixel (issue 276)
                .when(cursor_outline(is_cursor, selected, self.selected.len(), self.focus_walk, self.tc_on), |d| {
                    d.child(div().absolute().inset_0().rounded(theme::RADIUS_SM).border_1().border_color(p.selection_border))
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if names_only && !this.hits_name(ei, ev.position) {
                            this.text_hit = false;
                            this.name_hit = false;
                            this.icon_hit = false;
                            this.slow_click = None;
                            this.hover_pick = None;
                            return;
                        }
                        this.on_row_mouse_down(vi, ev, window, cx);
                    }),
                )
                .on_mouse_up(MouseButton::Left, cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                    if !names_only || this.hits_name(ei, ev.position) {
                        this.on_row_mouse_up(vi, ev, cx);
                    }
                }))
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if details_right_click_hits_item(names_only, renaming_row, this.hits_name(ei, ev.position)) {
                            this.on_row_right_down(vi, Some(ev.position), window, cx);
                        }
                    }),
                )
                .when_some(self.path_of(ei), |d, path| file_drop_target(d, path, e.is_dir(), &p, Some(cx.entity().downgrade())))
                .on_mouse_down(MouseButton::Middle, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                    if !names_only || this.hits_name(ei, ev.position) {
                        this.middle_open(vi, ev.modifiers.shift, ev.position, cx);
                    }
                }))
                .child(
                    h_flex()
                        .h_full()
                        .map(|d| match name_w {
                            Some(w) => d.w(px(w)).flex_shrink_0(),
                            None => d.flex_1().min_w(px(180.)),
                        })
                        .when(cx.global::<crate::settings::Settings>().windows_file_explorer_theme, |d| d.pl(px(22.)).pr_2().gap_1p5())
                        .when(!cx.global::<crate::settings::Settings>().windows_file_explorer_theme, |d| d.px_2().gap_2())
                        .items_center()
                        .overflow_hidden()
                        // Settings → "Show checkboxes when selecting items"
                        .when(checkboxes, |d| d.child(self.selection_check(vi, selected, "rowgrp", &p, cx)))
                        .child(div().flex_shrink_0().on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, _| this.icon_hit = true)).child(download_marked(link_marked(
                            faded(match &shell_icon {
                                // (an animated pack icon plays only with an element id, as in `grid_cell`)
                                Some(im) if im.frame_count() > 1 => img(im.clone()).size(px(16.)).flex_shrink_0().id(("anim-row-icon", ei as usize)).into_any_element(),
                                Some(im) => img(im.clone()).size(px(16.)).flex_shrink_0().into_any_element(),
                                None => crate::settings::loading_icon(icons::icon_for(cat), px(16.), theme::kind_color(cat, p.dark), e.is_dir()),
                            }, dim, px(16.)),
                            px(16.),
                            e.link,
                            overlay,
                        ), self.part_frac(ei))).map(|d| if names_only {
                            Self::name_target(d, vi, ei, true, hover_select, hand, cx)
                        } else { d.into_any_element() }))
                        .child(name_el)
                        // encrypted: an archive member that needs a password, or an EFS file
                        .children((e.attrs & rf_core::attrs::ENCRYPTED != 0).then(|| Icon::new(L::Lock).size(px(12.)).flex_shrink_0().text_color(p.text_secondary)))
                        .children(tag_dots)
                        .children(git_badge)
                        .children(compare_marks.as_ref().and_then(|m| self.compare_mark_of(m, ei)).map(|m| compare::badge(m, vi)))
                        // (not while the rename box is there: it took half the column with the box, which then showed only part
                        // of the name and scrolled it, issue 449)
                        // Right-clicking the blank space to the right of the name opens the folder's background menu only when
                        // selection is limited to name and icon (issues 2553, 3711); with full-row selection the whole row belongs
                        // to the item.
                        .when(!renaming_row, |d| {
                            d.child(
                                div()
                                    .flex_1()
                                    .h_full()
                                    .when(names_only, |d| {
                                        d.on_mouse_down(
                                            MouseButton::Right,
                                            cx.listener(|this, _: &MouseDownEvent, window, cx| this.on_background_right_down(window, cx)),
                                        )
                                    }),
                            )
                        })
                        .children(cloud_badge),
                )
                // the columns after Name: clipped to what the pane shows and scrolled sideways together (issues 342, 372)
                .child(div().h_full().flex().items_center().flex_shrink(1.).min_w_0().overflow_hidden().child(h_flex().h_full().items_center().flex_shrink_0().relative().left(px(-h_off))
                .children({
                    // in the order of the headers (dragged by the user)
                    let mut cells: Vec<(ColKey, AnyElement)> = Vec::new();
                    cells.extend(tag_cell.map(|c| (ColKey::Tags, c.into_any_element())));
                    cells.extend(git_cell.map(|c| (ColKey::Git, c.into_any_element())));
                    cells.extend(sync_cell.map(|c| (ColKey::Sync, c.into_any_element())));
                    cells.extend(commit_cells);
                    cells.extend(age_now.map(|now| {
                        // the later of modified and created, as the tint of the other views (a copied file keeps its source's date);
                        // minutes rounded as Date modified's "22 min ago" is, so that the two agree
                        let changed = e.modified_ms.max(e.created_ms);
                        let badge = heat_minutes(changed, now).zip(heat_badge(changed, now, p.dark, p.liquid)).map(|(m, badge)| {
                            h_flex()
                                .w(age_badge_w)
                                .max_w_full()
                                .h(px(age_badge_h))
                                .px(px(5.))
                                .items_center()
                                .justify_end()
                                .rounded(theme::RADIUS_SM)
                                .bg(badge.fill)
                                .when_some(badge.edge, |d, edge| d.border_1().border_color(edge))
                                .text_color(badge.text)
                                .text_size(age_badge_text)
                                .line_height(px(age_badge_h - 2.))
                                .child(div().min_w_0().whitespace_nowrap().overflow_hidden().text_ellipsis().child(file_age::label(m.round() as u64)))
                        });
                        let cell = h_flex().w(px(cw[AGE_COL])).flex_shrink_0().px_2().items_center().justify_center().overflow_hidden().children(badge);
                        (ColKey::ModifiedAge, cell.into_any_element())
                    }));
                    cells.extend(show_date.then(|| (ColKey::Modified, {
                    div()
                        .w(px(cw[0]))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .text_color(p.text_secondary)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(Self::held_text(format::datetime(e.modified_ms), cx))
                        .into_any_element()
                    })));
                    cells.extend(show_created.then(|| (ColKey::Created, {
                    div()
                        .w(px(cw[1]))
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .text_color(p.text_secondary)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(Self::held_text(format::datetime(e.created_ms), cx))
                        .into_any_element()
                    })));
                    cells.extend(show_type.then(|| (ColKey::Kind,
                    div()
                        .w(type_w)
                        .flex_shrink_0()
                        .px_2()
                        .flex()
                        .text_color(p.text_secondary)
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(Self::held_text(
                            if search_mode { self.parent_of(ei).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default() } else { icons::type_label(e) },
                            cx,
                        ))
                        .into_any_element(),
                    )));
                    if show_size {
                    let cell = div().w(px(cw[3])).flex_shrink_0().px_2().flex().justify_end().whitespace_nowrap().overflow_hidden();
                    let cell = match calc_link {
                        // "Boyutu hesapla": measures just this folder (doesn't select the row)
                        Some(dir) => cell.child(
                            div()
                                .id(("calc-size", vi))
                                .text_xs()
                                .text_color(p.text_tertiary)
                                .cursor_pointer()
                                .hover(|s| s.text_color(p.accent).underline())
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(t!("Boyutu hesapla"))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.measure_by_hand(dir.clone(), cx);
                                    }),
                                ),
                        ),
                        None => {
                            let text = if !e.is_dir() { format::size(e.size) } else { dir_size.clone().unwrap_or_default() };
                            cell.text_color(p.text_secondary).text_ellipsis().child(Self::held_text(text, cx))
                        }
                    };
                    cells.push((ColKey::Size, cell.into_any_element()));
                    }
                    in_col_order(&col_order(&self.col_prefs(cx).order), cells)
                })
                .children(prop_cells)))
                .on_hover(cx.listener(move |this, on: &bool, window, cx| {
                    this.item_hover(vi, *on, window, cx);
                    if hover_select && !names_only {
                        this.hover_row(vi, *on, cx);
                    }
                }));
            out.push(row.into_any_element());
        }
        self.props_after_rows(shown, prop_ctx.is_some(), cx);
        out
    }

    fn render_details(&mut self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let count = self.visible.len();
        // A refresh or filter can remove the list in the middle of a drag.
        if !can_marquee(self.error.is_some(), count) {
            self.marquee = None;
            self.drag_origin = None;
            self.marquee_over = 0.;
        }
        let list_rows_before = std::mem::take(&mut self.list_rows);
        // (every group folded leaves no item but the groups' headers: that is not an empty folder)
        let shown = count.max(self.rows.len());
        if self.view_mode == ViewMode::Details && heat_column(cx.global::<crate::settings::Settings>()) && count > 0 {
            // Only a rendered Details pane arms the next tick. Hidden tabs stop after the pending tick.
            if self.age_refresh.is_none() {
                self.age_refresh = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_secs(30)).await;
                    let _ = this.update(cx, |view, cx| {
                        view.age_refresh = None;
                        cx.notify();
                    });
                }));
            }
        } else {
            self.age_refresh = None;
        }
        let mut side_bar = false;
        // Details and Grid get a scrollbar over the list (Columns has one list per column).
        let mut list_body = false;
        let body: AnyElement = if let Some(err) = &self.error {
            if rf_win::ListError::is_no_media_text(err) {
                let is_optical = self.location().path().and_then(|path| path.to_str()).and_then(|s| {
                    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
                    let mut chars = s.chars();
                    let l = chars.next()?;
                    (chars.next() == Some(':')).then_some(l)
                }).is_some_and(|l| {
                    self.places.read(cx).drives.iter().any(|d| d.kind == rf_win::DriveKind::Optical && d.letter.eq_ignore_ascii_case(&l))
                });
                let icon = if is_optical { L::Disc3 } else { L::Usb };
                let sub = if is_optical { t!("Bir disk takın") } else { t!("Bir disk veya bellek kartı takın") };
                empty_state(p, icon, crate::i18n::td(err), sub).into_any_element()
            } else {
                empty_state(p, L::TriangleAlert, crate::i18n::td(err), t!("Klasör açılamadı")).into_any_element()
            }
        } else if shown == 0 && self.loading && self.load_started.elapsed() >= SLOW_LOAD {
            let text = self.search_stage.map_or_else(|| t!("Yükleniyor…").to_string(), |s| s.text().to_string());
            empty_state(p, L::LoaderCircle, text, "").into_any_element()
        } else if shown == 0 && !self.loading {
            // (a search that found nothing is no empty folder)
            let msg = if self.filter.query.is_empty() && !matches!(self.location(), Location::Search { .. }) { t!("Bu klasör boş") } else { t!("Eşleşen öğe yok") };
            empty_state(p, L::FolderOpen, msg.to_string(), "").into_any_element()
        } else if self.view_mode == ViewMode::Columns {
            self.render_columns(p, cx)
        } else if self.column_list(cx) {
            side_bar = true;
            self.render_column_list(list_rows_before, window, cx)
        } else if self.view_mode == ViewMode::Grid {
            let avail = self.content_width - px(12.);
            if self.grid_style == GridStyle::List {
                let s = cx.global::<crate::settings::Settings>();
                let (size, ext) = (s.list_item_width.min(LIST_WIDTHS.len() as u8), ExtDisplay::from_settings(s));
                self.list_size = size;
                self.list_tile_w = self.list_cell_width(f32::from(avail), ext, list_chrome(cx), window);
            }
            let cols = ((avail / (self.grid_tile_w() + GRID_GAP)).floor() as usize).max(1);
            self.grid_cols = cols;
            list_body = true;
            if self.photos() {
                let total = self.photo_layout_now().total;
                uniform_list("photos", total, cx.processor(|this, range, window, cx| this.render_photo_units(range, window, cx)))
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .py_2()
                    .px(px(6.))
                    .into_any_element()
            } else {
                let rows = if self.grid_grouped() { self.grid_units_now().0.len() } else { count.div_ceil(cols) };
                uniform_list("grid", rows, cx.processor(|this, range, window, cx| this.render_grid_rows(range, window, cx)))
                    .track_scroll(&self.scroll)
                    .flex_1()
                    .py_2()
                    .px(px(6.))
                    .into_any_element()
            }
        } else {
            let n_rows = if self.grouped() { self.rows.len() } else { count };
            list_body = true;
            uniform_list("rows", n_rows, cx.processor(|this, range, window, cx| this.render_rows(range, window, cx)))
                .track_scroll(&self.scroll)
                .flex_1()
                .py_1()
                .pl(px(6.))
                .pr(px(6. + self.gutter()))
                .into_any_element()
        };
        // Keep Details column headers and scrollbars fixed in place while only the scrollable body slides and fades.
        let body = self.wrap_nav_anim(body, self.view_mode != ViewMode::Columns);
        // Photos: the month and year of the top of the view float at the top right once the list has moved off its first header (the
        // years along the scrollbar, as a label that follows the scroll: the scrollbar is the kit's and has no marks to hang them on)
        let photo_pill = (list_body && self.photos())
            .then(|| {
                let off = -f32::from(self.scroll.0.borrow().base_handle.offset().y);
                let layout = self.photo_layout_now();
                let label = (off > 8. + photos::UNIT * 9.).then(|| layout.header_at(((off - 8.) / photos::UNIT) as usize).cloned()).flatten()?;
                Some(
                    div()
                        .absolute()
                        .top(px(10.))
                        .right(px(22.))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(p.card_bg)
                        .border_1()
                        .border_color(p.border)
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.text)
                        .child(crate::i18n::td(&label)),
                )
            })
            .flatten();
        let this = cx.entity();
        let width_probe = canvas(
            move |bounds, window, cx| {
                let changed = this.update(cx, |v, cx| {
                    v.content_origin = bounds.origin;
                    v.content_height = bounds.size.height;
                    v.viewport = window.viewport_size();
                    let changed = v.content_width != bounds.size.width;
                    if changed {
                        v.content_width = bounds.size.width;
                        LAST_CONTENT_WIDTH.with(|w| w.set(bounds.size.width));
                        cx.notify();
                    }
                    changed
                });
                // Width-dependent layout (columns, grid) was built with the old width: redraw.
                if changed {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        // (the pane got wider, a column narrower: the sideways offset stays within what there is to scroll to)
        let details = self.view_mode == ViewMode::Details && list_body;
        self.h_off = if details { self.h_off.clamp(0., self.sideways_most(cx)) } else { 0. };
        let sideways = if details { self.sideways_bar(p, cx) } else { None };
        let header = (self.view_mode == ViewMode::Details).then(|| self.render_header(p, cx));
        let parent_row = self.render_parent_row(p, window, cx);
        v_flex()
            .size_full()
            .relative()
            .child(width_probe)
            .children(header)
            .child(
                div()
                    .id("rows-bg")
                    // the list a screen reader finds the rows in (Details, Grid and List; the rows say why it is a ListBox)
                    .role(Role::ListBox)
                    .aria_label(t!("Dosya listesi"))
                    .flex_1()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                            window.focus(&this.focus, cx);
                            // Settings → "Double-click an empty area to go up": when both clicks were made on the empty area of
                            // this listing (a double click that opened this folder does not also leave it)
                            let second = is_second_click(ev.click_count);
                            let double = second && completes_double(this.first_click.as_ref(), this.load_serial, None);
                            this.first_click = (!second).then(|| FirstClick { load: this.load_serial, name: None });
                            if !second {
                                this.col_pick = None;
                            } else if !double && this.finish_col_pick(cx) {
                                return;
                            }
                            if double && cx.global::<crate::settings::Settings>().double_click_up && !(ev.modifiers.control && cx.global::<crate::settings::Settings>().ctrl_double_new_tab) {
                                this.up(cx);
                                return;
                            }
                            if !(ev.modifiers.control || ev.modifiers.shift) && !this.selected.is_empty() {
                                this.selected.clear();
                                this.focus_walk = false;
                                cx.notify();
                            }
                            this.begin_marquee(ev);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _: &MouseDownEvent, window, cx| {
                            this.on_background_right_down(window, cx);
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Right,
                        cx.listener(|this, _: &MouseUpEvent, window, cx| {
                            if this.right_press.take().is_some() {
                                this.show_context_menu(false, window, cx);
                            }
                        }),
                    )
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.drag_origin = None;
                            if this.marquee.take().is_some() {
                                cx.notify();
                            }
                        }),
                    )
                    // the button let go outside the list (over the toolbar, the tabs, the sidebar): the selection box ends there too.
                    // It stayed on the screen until the pointer came back over the list (issue 303).
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _: &MouseUpEvent, _, cx| {
                            this.drag_origin = None;
                            if this.marquee.take().is_some() {
                                cx.notify();
                            }
                        }),
                    )
                    .relative()
                    .children(self.render_marquee(p))
                    // Ctrl and the wheel change the size of the items, as in Explorer (issue 62: "make sure that the mouse wheel can
                    // adjust the size as it is done in windows explorer"); heard before the list, which would scroll instead
                    .child({
                        let me = cx.entity().downgrade();
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                // Follow a held press even when its first move lands over the preview pane, sidebar or outside
                                // the window. A list-only listener missed that move, leaving the file selected but never dragged.
                                let view = me.clone();
                                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                                    if phase != DispatchPhase::Capture {
                                        return;
                                    }
                                    let _ = view.update(cx, |v, cx| {
                                        // (the pointer is in the window again: the items' details cards may show)
                                        if std::mem::take(&mut v.pointer_away) {
                                            cx.notify();
                                        }
                                        if let Some((at, grabbed)) = v.right_press {
                                            if ev.pressed_button != Some(MouseButton::Right) {
                                                v.right_press = None;
                                            } else if (ev.position - at).x.abs() + (ev.position - at).y.abs() > px(8.) {
                                                // Windows follows the right button too, so the drop asks what to do.
                                                v.right_press = None;
                                                v.start_drag_out(grabbed, window, cx);
                                            }
                                            return;
                                        }
                                        if v.marquee.is_none() {
                                            v.on_drag_motion(ev, window, cx);
                                        }
                                        if v.marquee.is_none() {
                                            return;
                                        }
                                        if ev.pressed_button == Some(MouseButton::Left) {
                                            v.marquee_moved(ev.position, bounds, cx);
                                        } else {
                                            // (the button came up where nothing told us)
                                            v.marquee = None;
                                            cx.notify();
                                        }
                                    });
                                });
                                // The pointer left the window: the items' details cards are put away (`pointer_away`).
                                let view = me.clone();
                                window.on_mouse_event(move |_: &MouseExitEvent, _, _, cx| {
                                    let _ = view.update(cx, |v, cx| {
                                        if !v.pointer_away {
                                            v.pointer_away = true;
                                            crate::hover_tip::dismiss(cx);
                                            cx.notify();
                                        }
                                    });
                                });
                                // A touchpad pinch over the list: the item size, as Ctrl+wheel does it (issue 2858; Settings:
                                // "pinch_zoom", off by default). Windows' Direct Manipulation reports a pinch only when the scale
                                // actually moved, and GPUI drops the event everywhere else, so a pinch that never reaches this
                                // list changes nothing. The folders remember their size through the same `zoom` path Ctrl+wheel
                                // and Ctrl+= use, so nothing about a pinch needs storing of its own.
                                let pinch = me.clone();
                                window.on_mouse_event(move |ev: &PinchEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture || !bounds.contains(&ev.position) {
                                        return;
                                    }
                                    if !cx.global::<crate::settings::Settings>().pinch_zoom {
                                        return;
                                    }
                                    let _ = pinch.update(cx, |v, cx| {
                                        let (steps, rest) = pinch_steps(v.pinch_acc, ev.delta);
                                        v.pinch_acc = rest;
                                        for step in steps {
                                            v.zoom(step, cx);
                                        }
                                    });
                                    cx.stop_propagation();
                                });
                                // Shift and the wheel, or a sideways wheel (a touchpad): the Details columns after Name scroll sideways
                                // (issues 342, 372), when there is somewhere to go
                                let side = me.clone();
                                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture || ev.modifiers.control || !bounds.contains(&ev.position) {
                                        return;
                                    }
                                    let (x, y) = match ev.delta {
                                        ScrollDelta::Lines(p) => (p.x * 40., p.y * 40.),
                                        ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
                                        // (a wheel set to one screen at a time: a page is the width and the height of the list)
                                    };
                                    let dx = if x != 0. { x } else if ev.modifiers.shift { y } else { 0. };
                                    if dx == 0. {
                                        return;
                                    }
                                    let used = side
                                        .update(cx, |v, cx| {
                                            if v.view_mode != ViewMode::Details || v.sideways_most(cx) < 1. {
                                                return false;
                                            }
                                            let to = v.h_off - dx;
                                            v.scroll_sideways_to(to, cx);
                                            true
                                        })
                                        .unwrap_or(false);
                                    if used {
                                        cx.stop_propagation();
                                    }
                                });
                                let me = me.clone();
                                window.on_mouse_event(move |ev: &ScrollEvent, phase, _, cx| {
                                    if phase != DispatchPhase::Capture || !ev.modifiers.control || !bounds.contains(&ev.position) {
                                        return;
                                    }
                                    // (Settings: Ctrl+wheel only scrolls, issue 2174)
                                    if cx.global::<crate::settings::Settings>().ctrl_wheel_scrolls {
                                        return;
                                    }
                                    // (with Shift held the wheel arrives as a sideways scroll; a mouse's notch comes as the lines Windows
                                    // scrolls for one, 3 out of the box, and is one step, as in Explorer: issue 333, a notch skipped two
                                    // layouts)
                                    let dy = match ev.delta {
                                        ScrollDelta::Lines(p) => {
                                            rf_win::appvolume::notches_of_lines(if p.y != 0. { p.y } else { p.x }, rf_win::appvolume::wheel_lines()) * ZOOM_STEP
                                        }
                                        ScrollDelta::Pixels(p) => f32::from(if p.y != px(0.) { p.y } else { p.x }),
                                        // (a wheel set to one screen at a time: a page is one notch, one step of zoom)
                                    };
                                    let shift = ev.modifiers.shift;
                                    let _ = me.update(cx, |v, cx| {
                                        let layouts = cx.global::<crate::settings::Settings>().ctrl_wheel_layouts;
                                        v.zoom_acc += dy;
                                        while v.zoom_acc >= ZOOM_STEP || v.zoom_acc <= -ZOOM_STEP {
                                            let step = if v.zoom_acc > 0. { 1 } else { -1 };
                                            v.zoom_acc -= step as f32 * ZOOM_STEP;
                                            match (layouts, shift) {
                                                (true, false) => v.step_layout(step, cx),
                                                (true, true) => v.step_size(step, cx),
                                                (false, _) => v.zoom(step, cx),
                                            }
                                        }
                                    });
                                    cx.stop_propagation();
                                });
                            },
                        )
                        .absolute()
                        .size_full()
                    })
                    // (the tiles move under a still pointer: the hovered tile is found again by the next move, `grid_hover`)
                    .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                        if this.grid_hover.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_hover(cx.listener(|this, on: &bool, _, cx| {
                        if !*on && this.grid_hover.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .on_drag_move::<ExternalPaths>(cx.listener(|this, ev: &DragMoveEvent<ExternalPaths>, window, cx| {
                        // (only while the pointer is over the list: every listener hears every move, and the tree's or a tab's
                        // own effect must not be overwritten by the list's)
                        let inside = ev.bounds.contains(&ev.event.position);
                        let menu = &cx.global::<crate::settings::Settings>().menu;
                        let ring_on = menu.convert_ring;
                        // (an open ring takes the moves outside the list too: a slice may lie over the toolbar)
                        let (ring_owns, notify, wait) = if inside || this.ring.open.is_some() {
                            this.ring_drag_move(ev.event.position - ev.bounds.origin, ev.drag(cx).paths(), ring_on)
                        } else {
                            (false, false, None)
                        };
                        if notify {
                            cx.notify();
                        }
                        if let Some(serial) = wait {
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(crate::convert_ring::DWELL).await;
                                let _ = this.update(cx, |v, cx| v.ring_open(serial, cx));
                            })
                            .detach();
                        }
                        if !ring_owns
                            && inside
                            && let Some(dir) = this.current_dir().or_else(|| this.shell_dest())
                        {
                            show_drop_effect(ev.drag(cx).paths(), &dir);
                        }
                        let speed = if inside && !ring_owns {
                            drag_edge_speed(f32::from(ev.event.position.y - ev.bounds.top()), f32::from(ev.bounds.size.height))
                        } else {
                            0.
                        };
                        this.drag_near_edge(speed, window, cx);
                    }))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        this.drag_edge = None;
                        this.ring.end();
                        if let Some(dir) = this.current_dir() {
                            crate::workspace::drop_files(paths, dir, cx);
                        } else if let Some(dest) = this.shell_dest() {
                            // a phone's folder: Windows' engine copies onto the device, then the folder is read again (issue 221)
                            let view = cx.entity().downgrade();
                            crate::workspace::drop_files_then(paths, dest, cx, move |cx| {
                                let _ = view.update(cx, |v, cx| v.refresh(cx));
                            });
                        }
                    }))
                    .children(parent_row)
                    .child(body)
                    .children(photo_pill)
                    // the convert ring, over the list: it takes the drop (a folder's row under it must not), see `ring_drag_move`
                    .children(self.ring.open.as_ref().map(|r| {
                        // (the arrow turns, a held slice arms: drawn again every frame while it is open)
                        if crate::settings::animations() {
                            window.request_animation_frame();
                        }
                        let click = r.mode == crate::convert_ring::Mode::Click;
                        // on the window's top layer, in a square of its own: a slice over the toolbar is the ring's, not the toolbar's
                        let half = crate::convert_ring::box_half(r.targets.len());
                        let corner = self.content_origin + r.center - point(px(half), px(half));
                        deferred(anchored().position(corner).child(
                        div()
                            .id("convert-ring")
                            .size(px(half * 2.))
                            .occlude()
                            .on_drop(cx.listener(|this, _: &ExternalPaths, window, cx| {
                                cx.stop_propagation();
                                this.ring_drop(window, cx);
                            }))
                            .when(click, |d| {
                                d.on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                                    let origin = this.content_origin;
                                    if let Some(ring) = this.ring.open.as_mut() {
                                        let at = ev.position - origin - ring.center;
                                        if ring.point_at(f32::from(at.x), f32::from(at.y)) {
                                            cx.notify();
                                        }
                                    }
                                }))
                                // a click on a slice chooses it (held: its settings); anywhere else puts the ring away
                                .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.ring_drop(window, cx);
                                }))
                                .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    this.ring_drop(window, cx);
                                }))
                                .on_mouse_down(MouseButton::Right, cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.ring.end();
                                    cx.notify();
                                }))
                                // a press anywhere outside the ring's square puts it away
                                .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                    this.ring.end();
                                    cx.notify();
                                }))
                            })
                            .child(r.render(p, point(px(half), px(half)))),
                        ))
                        .with_priority(2)
                    }))
                    // last child: painted over the list, so its clicks and drags come first. Shown
                    // while scrolling and fading out after, like File Explorer's on Windows 11,
                    // so it doesn't sit over the right-aligned Size column; always, when Windows is
                    // told to keep scrollbars shown (issue 86)
                    .when(list_body && cx.global::<crate::settings::Settings>().show_scrollbar, |d| {
                        d.child(Scrollbar::vertical(&self.scroll).id("list-scrollbar").mode(scrollbar_mode()))
                    })
                    .when(side_bar && cx.global::<crate::settings::Settings>().show_scrollbar, |d| {
                        let base = self.scroll.0.borrow().base_handle.clone();
                        d.child(Scrollbar::horizontal(&base).id("list-hscrollbar").mode(scrollbar_mode()))
                    })
                    .children(sideways),
            )
            .into_any_element()
    }

    /// A click on a folder's tile on Home (Quick Access, a drive, a network place): as a folder in the list (issue 1240, as #440 did for
    /// the recent files): with "Open items with a single click" at Never, a click selects the tile and a double click opens it.
    /// At Home only (issue 3544) the tile opens on one click while folder views stay double click.
    fn home_tile_click(&mut self, path: PathBuf, ev: &ClickEvent, cx: &mut Context<Self>) {
        let single = home_tile_opens_on_single_click(cx.global::<crate::settings::Settings>().single_click);
        self.home_reveal = None;
        self.home_tile = None;
        if !self.picking && !single && ev.click_count() < 2 {
            self.home_selected = Some(path);
            cx.notify();
            return;
        }
        self.navigate(Location::Path(path), cx);
    }

    /// An arrow key on Home (issue 2072): Home draws its own tiles, not the folder's rows, so `move_cursor` had nothing to walk and
    /// the keys did nothing. They move the tile a click selects (`home_selected`) instead. False when not on Home.
    fn home_arrow(&mut self, step: HomeMove, cx: &mut Context<Self>) -> bool {
        if !matches!(self.location(), Location::Home) {
            return false;
        }
        let item = |g: &[HomeGroup], (gi, i): (usize, usize)| g.get(gi).and_then(|g| g.items.get(i)).map(|(p, _)| p.clone());
        let at = self.home_at.filter(|&at| self.home_selected.is_some() && item(&self.home_groups, at) == self.home_selected).or_else(|| {
            let sel = self.home_selected.as_ref()?;
            self.home_groups.iter().enumerate().find_map(|(gi, g)| g.items.iter().position(|(p, _)| p == sel).map(|i| (gi, i)))
        });
        let shape: Vec<(usize, usize)> = self.home_groups.iter().map(|g| (g.cols, g.items.len())).collect();
        let rows = home_page_rows(f32::from(self.home_scroll.bounds().size.height), self.home_tile_h);
        if let Some(next) = home_jump(&shape, at, step, rows) {
            self.home_select(next, cx);
        }
        true
    }

    /// Selects the tile `at` (group, tile) on Home; the page scrolls to it once it is drawn and its place is known
    /// (`home_reveal_probe`).
    fn home_select(&mut self, at: (usize, usize), cx: &mut Context<Self>) {
        self.home_at = Some(at);
        self.home_tile = self.home_groups.get(at.0).map(|g| (g.kind, at.1));
        self.home_selected = self.home_groups.get(at.0).and_then(|g| g.items.get(at.1)).map(|(p, _)| p.clone());
        let first = self.home_groups.iter().position(|g| !g.items.is_empty());
        self.home_reveal = Some(first == Some(at.0) && at.1 < self.home_groups[at.0].cols.max(1));
        cx.notify();
    }

    /// Letters typed on Home (the same few-letter search as in a folder): the selection goes to the next tile whose name starts with
    /// them, and the page scrolls to it. False when not on Home or no tile does.
    fn home_typeahead(&mut self, typed: &str, now: Instant, cx: &mut Context<Self>) -> bool {
        if !matches!(self.location(), Location::Home) {
            return false;
        }
        let fresh = now.duration_since(self.typeahead.1) > std::time::Duration::from_millis(900);
        if fresh {
            self.typeahead.0.clear();
        }
        self.typeahead.0.push_str(&rf_core::entry::fold_case(typed));
        self.typeahead.1 = now;
        let names: Vec<Vec<String>> = self.home_groups.iter().map(|g| g.names.iter().map(|n| rf_core::entry::fold_case(n)).collect()).collect();
        let at = self.home_at.filter(|&(g, i)| self.home_groups.get(g).and_then(|g| g.items.get(i)).map(|(p, _)| p) == self.home_selected.as_ref());
        let Some(found) = home_find(&names, at, &self.typeahead.0, fresh) else { return false };
        self.home_select(found, cx);
        true
    }

    /// Enter on Home (issue 2072): the selected tile opens as a double click opens it. False when not on Home or none is selected.
    fn home_enter(&mut self, cx: &mut Context<Self>) -> bool {
        if !matches!(self.location(), Location::Home) {
            return false;
        }
        let Some(path) = self.home_selected.clone() else { return false };
        let Some(&(_, is_dir)) = self.home_groups.iter().flat_map(|g| &g.items).find(|(p, _)| *p == path) else { return false };
        if is_dir {
            self.navigate(Location::Path(path), cx);
        } else if self.picking {
            cx.emit(FolderEvent::Picked(vec![path]));
        } else {
            open_in_background(path, cx);
        }
        true
    }

    /// Context menu for right-clicking empty space on the Home page (issue 2603).
    fn show_home_context_menu(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::fluent_menu::{Item, Menu, MenuIcon};

        let me = cx.entity().downgrade();
        let home_hidden = cx.global::<crate::settings::Settings>().home_hidden.clone();
        let mut items = Vec::new();

        {
            let me = me.clone();
            items.push(
                Item::action(t!("Yenile"), MenuIcon::Lucide(L::RotateCw), move |_, cx| {
                    let _ = me.update(cx, |v, cx| v.refresh(cx));
                })
                .hint("F5"),
            );
        }

        if !self.picking {
            items.push(Item::Separator);
            items.push(
                Item::action(t!("Yeni sekme"), MenuIcon::Lucide(L::Plus), move |window, cx| {
                    window.dispatch_action(Box::new(crate::actions::NewTab), cx);
                })
                .hint("Ctrl+T"),
            );
            items.push(
                Item::action(t!("Yeni pencere"), MenuIcon::Lucide(L::AppWindow), move |window, cx| {
                    window.dispatch_action(Box::new(crate::actions::NewWindow), cx);
                })
                .hint("Ctrl+N"),
            );
        }

        const SECTIONS: [(&str, &str); 6] = [
            ("quick", "Hızlı Erişim"),
            ("drives", "Sürücüler"),
            ("devices", "Cihazlar"),
            ("network", "Ağ konumları"),
            ("tags", "Etiketler"),
            ("recent", "Son kullanılanlar"),
        ];
        let section_items: Vec<Item> = SECTIONS
            .iter()
            .map(|&(key, label)| {
                let on = !home_hidden.iter().any(|h| h == key);
                Item::action(crate::i18n::t(label), MenuIcon::None, move |_, cx| {
                    crate::settings::update(cx, |s| {
                        s.home_hidden.retain(|h| h != key);
                        if on {
                            s.home_hidden.push(key.to_string());
                        }
                    });
                })
                .checked(on)
            })
            .collect();

        items.push(Item::Separator);
        items.push(Item::sub(t!("Ana sayfa bölümleri"), MenuIcon::Lucide(L::House), section_items));

        if !self.picking {
            items.push(
                Item::action(t!("Ayarlar"), MenuIcon::Lucide(L::Settings), move |window, cx| {
                    window.dispatch_action(Box::new(crate::actions::GoSettings), cx);
                })
                .hint("Ctrl+,"),
            );
        }

        crate::fluent_menu::show(Menu { quick: Vec::new(), items }, pos, window, cx);
    }

    fn render_home(&mut self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let places = self.places.read(cx);
        let pinned = places.pinned.clone();
        let drives = places.drives.clone();
        let windows_file_explorer_theme = cx.global::<crate::settings::Settings>().windows_file_explorer_theme;
        let sidebar_windows_icons = cx.global::<crate::settings::Settings>().sidebar_windows_icons;
        let devices = places.devices.clone();
        let network = places.network.clone();
        let (hidden, cleared, removed) = {
            let s = cx.global::<crate::settings::Settings>();
            (s.home_hidden.clone(), s.recent_cleared_ms, s.recent_removed.clone())
        };
        let shown = |k: &str| !hidden.iter().any(|h| h == k);
        let hidden_recent = cx.global::<crate::settings::Settings>().recent_hidden.clone();
        // "Clear" (cleared) and an item taken off on its own (removed, issue 2360) both only hide here until the item is used
        // again: nothing of Windows' own recent items is touched.
        let mut all_recent = places::recent_without_pub(places.recent.iter().filter(|r| r.used_ms > cleared).cloned().collect(), &removed);
        // items ticked out of the list: the same path used again later is newer and comes back
        all_recent.retain(|r| {
            let path = r.target.to_string_lossy();
            !hidden_recent.iter().any(|h| h.hides(&path, r.used_ms))
        });
        let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let mut recent: Vec<places::Recent> = all_recent
            .iter()
            .filter(|r| self.recent_when.keeps(r.created_ms, now_ms) && self.recent_size.keeps(r.size, r.is_dir))
            .cloned()
            .collect();
        sort_recent(&mut recent, self.recent_sort);
        // the ticked rows as the removal will store them: path and the moment it was used
        let selected_removals: Vec<(String, i64)> = all_recent
            .iter()
            .filter(|r| self.recent_selected.contains(&r.target))
            .map(|r| (r.target.to_string_lossy().into_owned(), r.used_ms))
            .collect();
        let recent_off = places.recent_off;
        // every tag with how many items carry it
        let tags: Vec<(u32, String, u32, usize)> = {
            let store = &cx.global::<crate::tags::Tags>().0;
            store.defs.iter().map(|d| (d.id, d.name.clone(), d.color, store.paths_with(d.id).len())).collect()
        };
        let home_selected = self.home_selected.clone();
        let home_probe_view = cx.entity();
        // a tile that a click selected (`home_tile_click`)
        // the tile the keys left selected is told by (section, place in it), so that a folder on Home twice is lit, and scrolled to, once;
        // after a click it is told by its path
        let sel_tile = self.home_tile.filter(|&(kind, i)| {
            self.home_groups.iter().find(|g| g.kind == kind).and_then(|g| g.items.get(i)).map(|(p, _)| p) == self.home_selected.as_ref()
        });
        let picked = move |kind: u8, i: usize, path: &Path| home_selected.as_deref() == Some(path) && sel_tile.is_none_or(|t| t == (kind, i));
        let card = |id: ElementId| {
            v_flex()
                .id(id)
                .p_3()
                .gap_2()
                .min_w_0()
                .rounded(theme::RADIUS)
                .bg(p.tile_bg)
                .border_1()
                .border_color(p.border)
                .cursor_pointer()
                .hover(|s| s.bg(p.tile_hover))
        };
        let section = |title: &'static str| div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title);
        let freedesktop = matches!(crate::settings::icon_theme(), crate::settings::IconThemePref::Freedesktop);
        let pack = crate::settings::icon_theme_pack();
        // All pack work is queued on the image cache; the first paint uses the Lucide fallback.
        let pack_icon = |cx: &mut Context<Self>, names: &[&'static str], size: f32| -> Option<Arc<RenderImage>> {
            if !freedesktop || pack.is_empty() || names.is_empty() {
                return None;
            }
            let px = (size as u32).max(crate::image_cache::ICON_PX);
            match self.images.update(cx, |c, cx| c.pack_picture_for_names(&pack, names, px, cx)) {
                crate::image_cache::PackPicture::Ready(im) => Some(im),
                _ => None,
            }
        };
        // Pinned folders and recent files: a real `desktop.ini` icon (and every .exe/.lnk) keeps the shell's own picture.
        // With no pack chosen Home keeps its Lucide icons, as on main.
        let item_icon = |cx: &mut Context<Self>, path: &std::path::Path, names: &[&'static str], cat: crate::icons::Category, ext: &str, is_dir: bool, size: f32| -> Option<Arc<RenderImage>> {
            if !freedesktop || pack.is_empty() {
                return None;
            }
            let px = (size as u32).max(crate::image_cache::ICON_PX);
            let own = matches!(ext.to_ascii_lowercase().as_str(), "exe" | "lnk");
            let kind = if is_dir { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let entry = rf_core::Entry::new(&name, kind, 0, 0, 0, if is_dir { 0x10 | 0x1 } else { 0x20 });
            let dir = path.parent().unwrap_or_else(|| std::path::Path::new(""));
            let names: Vec<&'static str> = if own { Vec::new() } else { names.to_vec() };
            let _ = cat;
            match self.images.update(cx, |c, cx| c.themed_or_native_picture(dir, &entry, &names, px, true, cx)) {
                crate::image_cache::PackPicture::Ready(im) => Some(im),
                _ => None,
            }
        };
        // an animated pack icon plays only with an element id: numbered in drawing order, as Home's cards don't all have ids of their own
        let anim_seq = std::cell::Cell::new(0usize);
        let home_icon = |picture: Option<Arc<RenderImage>>, fallback: L, size: f32, color: Option<Hsla>| -> AnyElement {
            match picture {
                Some(pic) if pic.frame_count() > 1 => {
                    anim_seq.set(anim_seq.get() + 1);
                    img(pic).size(px(size)).object_fit(ObjectFit::Contain).id(("home-anim-icon", anim_seq.get())).into_any_element()
                }
                Some(pic) => img(pic).size(px(size)).object_fit(ObjectFit::Contain).into_any_element(),
                None => {
                    let icon = Icon::new(fallback).size(px(size));
                    match color {
                        Some(color) => icon.text_color(color).into_any_element(),
                        None => icon.into_any_element(),
                    }
                }
            }
        };

        // equal-width columns: a card alone on the last row is as wide as the others
        let avail = f32::from(self.content_width) - 48.; // p_6 on both sides
        // the tiles a click selects, in the order they are drawn, for the arrow keys (issue 2072)
        let mut nav: Vec<HomeGroup> = Vec::new();
        if shown("quick") {
            nav.push(HomeGroup { cols: tile_cols(avail, 140., 220., 12.) as usize, items: pinned.iter().map(|f| (f.path.clone(), true)).collect(), names: pinned.iter().map(crate::places::pin_title).collect(), kind: 0 });
        }
        let mut pinned_grid = div().grid().grid_cols(tile_cols(avail, 140., 220., 12.)).gap_3();
        let labels = {
            let named: Vec<(String, &std::path::Path)> = pinned.iter().map(|f| (crate::places::pin_title(f), f.path.as_path())).collect();
            crate::places::pin_labels(&named)
        };
        for (i, f) in pinned.into_iter().enumerate() {
            let path = f.path.clone();
            let menu_path = f.path.clone();
            // the sidebar asks the shell for every pinned folder when its "Windows icons" switch is on, so a folder given a Windows
            // icon (imageres.dll, shell32.dll) showed it there and a drawn glyph here (Discord, 2026-12-16: "Different icons in sidebar and quick access")
            let shell_icon = if windows_file_explorer_theme || sidebar_windows_icons {
                self.images.update(cx, |images, cx| {
                    images.shell_icon_ui(&path.to_string_lossy(), 28, cx)
                })
            } else {
                self.images.update(cx, |images, cx| {
                    images.custom_folder_icon_ui(&path, 28, cx)
                })
            };
            let mut names = crate::icon_theme::special_folder_names(&f.path).to_vec();
            names.extend_from_slice(crate::icon_theme::FOLDER_NAMES);
            let picture = item_icon(cx, &f.path, &names, Category::Folder, "", true, 28.);
            pinned_grid = pinned_grid.child(
                card(("pin", i).into())
                    .child(home_icon(picture.or(shell_icon), f.icon, 28., (!windows_file_explorer_theme).then_some(p.accent)))
                    .child(div().text_sm().child(labels[i].clone()))
                    .when(picked(0, i, &path), |d| d.bg(p.selection).border_color(p.accent).child(home_reveal_probe(home_probe_view.clone())))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.home_tile_click(path.clone(), ev, cx)))
                    // the sidebar's menu for the folder (Open in a new tab, Remove from the sidebar, …), as the drive tiles have it
                    // (a Discord report: Quick access items had no right-click menu)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(FolderEvent::SidebarMenu(menu_path.clone()));
                        }),
                    ),
            );
        }

        // (the cards of each group: with the groups off they are all in the first)
        let split_drives = cx.global::<crate::settings::Settings>().home_split_drives;
        // the drives as rows of a table, as This PC's Details view has them (`home_drives_list`, 2026-12-14)
        let drives_list = cx.global::<crate::settings::Settings>().home_drives_list;
        // that table's columns: name, how full, total size, free space, file system (the name gives way first when it is narrow)
        const DL_NAME: f32 = 280.;
        const DL_BAR: f32 = 220.;
        const DL_SIZE: f32 = 100.;
        const DL_FS: f32 = 80.;
        let mut drive_cards: [Vec<AnyElement>; 3] = Default::default();
        let mut drive_roots: [Vec<(PathBuf, bool)>; 3] = Default::default();
        let mut drive_names: [Vec<String>; 3] = Default::default();
        for (i, d) in drives.into_iter().enumerate() {
            let slot = if !split_drives {
                0
            } else {
                match d.kind {
                    rf_win::DriveKind::Removable | rf_win::DriveKind::Optical => 1,
                    rf_win::DriveKind::Network => 2,
                    _ => 0,
                }
            };
            let root = d.root.clone();
            let usage_root = d.root.clone();
            let shell_icon = if windows_file_explorer_theme {
                self.images.update(cx, |images, cx| {
                    images.shell_icon_ui(&root.to_string_lossy(), 28, cx)
                })
            } else {
                None
            };
            let cloud_mount = crate::places::is_google_drive_mount(&d);
            let frac = d.used_fraction();
            let bar_color = if frac > 0.9 { p.danger } else { p.accent };
            let menu_root = root.clone();
            drive_roots[slot].push((root.clone(), true));
            drive_names[slot].push(crate::places::drive_name(&d));
            let drive_tile = (slot as u8 + 1, drive_roots[slot].len() - 1);
            if drives_list {
                let full: SharedString = crate::places::drive_name(&d).into();
                let tip = full.clone();
                let sized = |text: String| h_flex().w(px(DL_SIZE)).flex_shrink_0().justify_end().whitespace_nowrap().child(text);
                drive_cards[slot].push(
                    h_flex()
                        .id(("drive", i))
                        .h(px(36.))
                        .px_2()
                        .gap_3()
                        .items_center()
                        .text_sm()
                        .rounded(theme::RADIUS_SM)
                        .border_1()
                        .border_color(transparent_black())
                        .cursor_pointer()
                        .hover(|s| s.bg(p.hover))
                        .child(
                            h_flex()
                                .w(px(DL_NAME))
                                .min_w_0()
                                .gap_2()
                                .items_center()
                                .child(home_icon(pack_icon(cx, places::drive_icon_names(d.kind), 20.).or(shell_icon), places::drive_icon(&d), 20., (!windows_file_explorer_theme).then_some(p.text_secondary)))
                                .child(
                                    div()
                                        .id(("drive-name", i))
                                        .min_w_0()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .whitespace_nowrap()
                                        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                                        .child(full),
                                ),
                        )
                        .child(
                            div()
                                .w(px(DL_BAR))
                                .flex_shrink_0()
                                .h(px(if cloud_mount { 24. } else { 14. }))
                                .when(!cloud_mount, |bar| bar.bg(p.pressed).child(div().h_full().bg(bar_color).w(relative(frac))))
                                .when(cloud_mount, |bar| bar.text_color(p.text_secondary).child(t!("Bulut kotası için Google One’a bakın"))),
                        )
                        .child(sized(if !cloud_mount && d.total > 0 { format::size(d.total) } else { String::new() }))
                        .child(sized(if !cloud_mount && d.total > 0 { format::size(d.free) } else { String::new() }).text_color(p.text_secondary))
                        .child(div().w(px(DL_FS)).flex_shrink_0().pl_2().whitespace_nowrap().text_color(p.text_secondary).child(d.fs.clone()))
                        // where the space goes, as its own tab, as on the card
                        .child(
                            div()
                                .id(("drive-usage", i))
                                .size(px(24.))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(theme::RADIUS_SM)
                                .hover(|s| s.bg(p.hover))
                                .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Disk kullanımını göster")).build(w, cx))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(FolderEvent::OpenInNewTab(Location::DiskUsage(usage_root.clone())))
                                }))
                                .child(Icon::new(L::ChartPie).size(px(14.)).text_color(p.text_secondary)),
                        )
                        .when(picked(drive_tile.0, drive_tile.1, &root), |d| d.bg(p.selection).border_color(p.accent).child(home_reveal_probe(home_probe_view.clone())))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.home_tile_click(root.clone(), ev, cx)))
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                cx.emit(FolderEvent::SidebarMenu(menu_root.clone()));
                            }),
                        )
                        .into_any_element(),
                );
                continue;
            }
            drive_cards[slot].push(
                card(("drive", i).into())
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(home_icon(pack_icon(cx, places::drive_icon_names(d.kind), 28.).or(shell_icon), places::drive_icon(&d), 28., (!windows_file_explorer_theme).then_some(p.text_secondary)))
                            .child(
                                // (min_w_0 and the ellipsis: a long network drive name (a share name with its server) pushed
                                // the bar and the usage button out of the card)
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_1()
                                    .child({
                                        // the whole name on hover, as it is cut short when it does not fit
                                        let full: SharedString = crate::places::drive_name(&d).into();
                                        let tip = full.clone();
                                        div()
                                            .id(("drive-name", i))
                                            .text_sm()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .whitespace_nowrap()
                                            .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
                                            .child(full)
                                    })
                                    .when(!cloud_mount, |tile| tile.child(
                                        div()
                                            .h(px(6.))
                                            .w_full()
                                            .rounded_full()
                                            .bg(p.pressed)
                                            .child(div().h_full().rounded_full().bg(bar_color).w(relative(frac))),
                                    ))
                                    // free of total, and how full in per cent at the right (a Discord request: the card had room for it)
                                    .child(
                                        h_flex()
                                            .justify_between()
                                            .gap_2()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_xs()
                                            .text_color(p.text_secondary)
                                            .child(div().min_w_0().overflow_hidden().text_ellipsis().child(if cloud_mount { t!("Bulut kotası için Google One’a bakın").to_string() } else if d.total > 0 { crate::rtl::capacity_line(&format::size(d.free), t!("boş"), &format::size(d.total)) } else { String::new() }))
                                            .when(!cloud_mount && d.total > 0, |r| r.child(div().flex_shrink_0().child(format!("{}%", (frac * 100.).round() as u32)))),
                                    ),
                            )
                            // where the space goes, as its own tab (the card itself opens the drive)
                            .child(
                                div()
                                    .id(("drive-usage", i))
                                    .size(px(28.))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(theme::RADIUS_SM)
                                    .hover(|s| s.bg(p.hover))
                                    .tooltip(|w, cx| gpui_kit::component::tooltip::Tooltip::new(t!("Disk kullanımını göster")).build(w, cx))
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(FolderEvent::OpenInNewTab(Location::DiskUsage(usage_root.clone())))
                                    }))
                                    .child(Icon::new(L::ChartPie).size(px(16.)).text_color(p.text_secondary)),
                            ),
                    )
                    .when(picked(drive_tile.0, drive_tile.1, &root), |d| d.bg(p.selection).border_color(p.accent).child(home_reveal_probe(home_probe_view.clone())))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.home_tile_click(root.clone(), ev, cx)))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |_, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            cx.emit(FolderEvent::SidebarMenu(menu_root.clone()));
                        }),
                    )
                    .into_any_element(),
            );
        }
        let mut drive_sections: Vec<AnyElement> = Vec::new();
        if shown("drives") {
            let [local, removable, network_drives] = drive_cards;
            let groups: [(&str, &'static str, Vec<AnyElement>); 3] = if split_drives {
                [("drives_local", t!("Yerel diskler"), local), ("drives_removable", t!("Çıkarılabilir sürücüler"), removable), ("drives_network", t!("Ağ sürücüleri"), network_drives)]
            } else {
                [("drives", t!("Sürücüler"), local), ("drives_removable", "", removable), ("drives_network", "", network_drives)]
            };
            for (((key, title, cards), roots), names) in groups.into_iter().zip(drive_roots).zip(drive_names) {
                if cards.is_empty() || !shown(key) {
                    continue;
                }
                if drives_list {
                    // one column, so the arrow keys go up and down the rows
                    nav.push(HomeGroup { cols: 1, items: roots, names, kind: drive_kind(key) });
                    let head = |text: &'static str, w: f32, end: bool| h_flex().w(px(w)).flex_shrink_0().when(end, |d| d.justify_end()).whitespace_nowrap().child(text);
                    let header = h_flex()
                        .h(px(28.))
                        .px_2()
                        .gap_3()
                        .items_center()
                        .text_xs()
                        .text_color(p.text_secondary)
                        .border_b_1()
                        .border_color(p.border)
                        .child(h_flex().w(px(DL_NAME)).min_w_0().child(t!("Ad")))
                        .child(head(t!("Doluluk"), DL_BAR, false))
                        .child(head(t!("Toplam boyut"), DL_SIZE, true))
                        .child(head(t!("Boş alan"), DL_SIZE, true))
                        .child(head(t!("Dosya sistemi"), DL_FS, false).pl_2());
                    // (as wide as its columns: the header's line stopped nowhere on a wide window)
                    let table_w = DL_NAME + DL_BAR + 2. * DL_SIZE + DL_FS + 24. + 5. * 12. + 16.;
                    drive_sections.push(v_flex().gap_2().child(section(title)).child(v_flex().max_w(px(table_w)).gap_0p5().child(header).children(cards)).into_any_element());
                    continue;
                }
                nav.push(HomeGroup { cols: tile_cols(avail, 240., 340., 12.) as usize, items: roots, names, kind: drive_kind(key) });
                drive_sections.push(
                    v_flex().gap_4().child(section(title)).child(div().grid().grid_cols(tile_cols(avail, 240., 340., 12.)).gap_3().children(cards)).into_any_element(),
                );
            }
        }

        // phones and cameras (not drives): none connected = no group at all
        let has_devices = !devices.is_empty();
        let mut device_grid = div().grid().grid_cols(tile_cols(avail, 240., 340., 12.)).gap_3();
        for (i, d) in devices.into_iter().enumerate() {
            let loc = Location::Shell { parsing: d.parsing.clone(), name: d.name.clone() };
            device_grid = device_grid.child(
                card(("device", i).into())
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(home_icon(pack_icon(cx, &["multimedia-player", "drive-removable-media"], 28.), L::Usb, 28., Some(p.text_secondary)))
                            .child(div().flex_1().min_w_0().text_sm().overflow_hidden().text_ellipsis().whitespace_nowrap().child(d.name)),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(loc.clone(), cx))),
            );
        }

        let mut tag_grid = div().grid().grid_cols(tile_cols(avail, 140., 220., 12.)).gap_3();
        let has_tags = !tags.is_empty() && shown("tags");
        for (id, name, color, count) in tags {
            tag_grid = tag_grid.child(
                card(("home-tag", id as usize).into())
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().size(px(10.)).flex_shrink_0().rounded_full().bg(crate::tags::color(color)))
                            .child(div().flex_1().min_w_0().text_sm().overflow_hidden().text_ellipsis().whitespace_nowrap().child(crate::i18n::td(&name))),
                    )
                    .child(div().text_xs().text_color(p.text_secondary).child(crate::i18n::items(count)))
                    .on_click(cx.listener(move |this, _, _, cx| this.navigate(Location::Tag(id), cx))),
            );
        }

        let mut network_grid = div().grid().grid_cols(tile_cols(avail, 240., 340., 12.)).gap_3();
        let has_network = !network.is_empty() && shown("network");
        if has_network {
            nav.push(HomeGroup { cols: tile_cols(avail, 240., 340., 12.) as usize, items: network.iter().map(|(_, t)| (t.clone(), true)).collect(), names: network.iter().map(|(n, _)| n.clone()).collect(), kind: 4 });
        }
        for (i, (name, target)) in network.into_iter().enumerate() {
            let shown_target = target.to_string_lossy().into_owned();
            network_grid = network_grid.child(
                card(("home-net", i).into())
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(home_icon(pack_icon(cx, &["folder-network", "network-workgroup"], 28.), L::Network, 28., Some(p.text_secondary)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(div().text_sm().overflow_hidden().text_ellipsis().whitespace_nowrap().child(crate::rtl::display_text(&name)))
                                    .child(div().text_xs().text_color(p.text_secondary).overflow_hidden().text_ellipsis().whitespace_nowrap().child(shown_target)),
                            ),
                    )
                    .when(picked(4, i, &target), |d| d.bg(p.selection).border_color(p.accent).child(home_reveal_probe(home_probe_view.clone())))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.home_tile_click(target.clone(), ev, cx))),
            );
        }

        let has_any_recent = !all_recent.is_empty() && shown("recent");
        let has_recent = !recent.is_empty() && shown("recent");
        // an empty list because Windows keeps none: said, with where to switch it on (issue 259)
        let recent_off_note = all_recent.is_empty() && recent_off && shown("recent");
        // the list has items, the two filters hid them all: said, so the filters stay and can be cleared
        let recent_filtered_out = has_any_recent && recent.is_empty();
        let has_devices = has_devices && shown("devices");
        if has_recent {
            nav.push(HomeGroup { cols: 1, items: recent.iter().map(|r| (r.target.clone(), r.is_dir)).collect(), names: recent.iter().map(|r| r.name.clone()).collect(), kind: 5 });
        }
        self.home_groups = nav;
        let mut recent_list = v_flex().gap_0p5().max_w(px(900.));
        let recent_times: Vec<String> = if has_recent { recent.iter().map(|r| format::datetime(r.used_ms)).collect() } else { Vec::new() };
        let time_w = if has_recent {
            let sm = px(f32::from(window.rem_size()) * 0.875);
            let font = window.text_style().font();
            let ts = window.text_system();
            let widest = recent_times
                .iter()
                .filter(|s| !s.is_empty())
                .map(|s| {
                    let run = TextRun { len: s.len(), font: font.clone(), color: Hsla::default(), background_color: None, underline: None, strikethrough: None };
                    f32::from(ts.layout_line(s, sm, &[run], None).width)
                })
                .fold(0., f32::max);
            recent_time_width(widest)
        } else {
            130.
        };
        let windows_icons = cx.global::<crate::settings::Settings>().windows_placeholder_icons;
        for (i, (r, time)) in recent.into_iter().zip(recent_times).enumerate() {
            // the marks item_icon gives a folder: a known or customised folder keeps its own Windows picture (issue 3025)
            let e = rf_core::Entry::new(&r.name, if r.is_dir { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File }, 0, 0, 0, if r.is_dir { 0x10 | 0x1 } else { 0x20 });
            let cat = icons::category(&e);
            let parent = r.target.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            let target = r.target.clone();
            let is_dir = r.is_dir;
            let ext = r.target.extension().and_then(|e| e.to_str()).unwrap_or_default();
            let names: Vec<&'static str> = if is_dir {
                let mut n = crate::icon_theme::special_folder_names(&r.target).to_vec();
                n.extend_from_slice(crate::icon_theme::FOLDER_NAMES);
                n
            } else if matches!(ext.to_ascii_lowercase().as_str(), "exe" | "lnk") {
                Vec::new()
            } else {
                crate::icon_theme::image_names(cat, ext)
            };
            let picture = item_icon(cx, &r.target, &names, cat, ext, is_dir, 16.);
            let use_win = windows_icons.applies(is_dir);
            // With the Windows icon theme the row asks for the same icon a folder row asks for (issue 3025). Home asked only for a
            // pack picture here. The outline icons stayed for good while folders showed the Windows icons.
            // Settings › "Windows' icons while pictures load": Windows' own icon for the item's type, as the lists show, instead of ours
            let picture = match (picture, r.target.parent()) {
                (None, Some(dir)) if !freedesktop || pack.is_empty() => self.images.update(cx, |c, cx| c.icon(dir, &e, cx)),
                (None, Some(dir)) if use_win => self.images.update(cx, |c, cx| c.windows_icon(dir, &e, crate::image_cache::row_icon_px(), cx)),
                (picture, _) => picture,
            };
            // folders under their Explorer name (Downloads → İndirilenler)
            let shown: String = if is_dir { rf_win::localized::label_if_known(&target).map_or_else(|| r.name.clone(), |l| l.to_string()) } else { r.name.clone() };
            let size_text: String = if is_dir { "—".into() } else { r.size.map(format::size).unwrap_or_default() };
            let selected = self.home_selected.as_deref() == Some(target.as_path()) && sel_tile.is_none_or(|t| t == (5, i));
            let checked = self.recent_selected.contains(&target);
            recent_list = recent_list.child(
                h_flex()
                    .id(("recent", i))
                    .group("rowgrp")
                    .h(theme::ROW_H)
                    .px_2()
                    .gap_3()
                    .items_center()
                    .rounded(theme::RADIUS_SM)
                    .text_sm()
                    .when(selected || checked, |d| d.bg(p.selection))
                    .when(selected, |d| d.child(home_reveal_probe(home_probe_view.clone())))
                    .hover(|s| s.bg(p.hover))
                    .cursor_pointer()
                    .child(
                        div()
                            .id(("recent-chk", i))
                            .size(px(16.))
                            .flex_shrink_0()
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .border_1()
                            .when(checked, |d| d.bg(p.accent).border_color(p.accent))
                            .when(!checked, |d| d.border_color(p.text_tertiary))
                            .when(checked, |d| d.child(Icon::new(L::Check).size(px(11.)).text_color(p.accent_text)))
                            .on_mouse_down(MouseButton::Left, {
                                let target = target.clone();
                                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.recent_chk_at = Some(Instant::now());
                                    if this.recent_selected.remove(&target) {
                                        if this.home_selected.as_deref() == Some(target.as_path()) {
                                            this.home_selected = this.recent_selected.iter().next().cloned();
                                        }
                                    } else {
                                        this.recent_selected.insert(target.clone());
                                        this.home_selected = Some(target.clone());
                                    }
                                    cx.notify();
                                })
                            }),
                    )
                    // (with Windows' icons, nothing of ours stands in for one still on its way)
                    .child(match picture {
                        None if use_win => div().size(px(16.)).flex_shrink_0().into_any_element(),
                        picture => home_icon(picture, icons::icon_for(cat), 16., Some(theme::kind_color(cat, p.dark))),
                    })
                    .child(div().w(px(260.)).flex_shrink_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(shown))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(p.text_tertiary)
                            .child(parent),
                    )
                    .child(
                        div()
                            .w(px(80.))
                            .flex_shrink_0()
                            .text_right()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(p.text_secondary)
                            .child(size_text),
                    )
                    .child(
                        div()
                            .w(px(time_w))
                            .flex_shrink_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(p.text_secondary)
                            .child(time),
                    )
                    // dragged out like a row of the list
                    .on_mouse_down(MouseButton::Left, {
                        let target = target.clone();
                        cx.listener(move |this, ev: &MouseDownEvent, _, _| this.home_press = Some((target.clone(), ev.position)))
                    })
                    .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, _| {
                        let Some((path, at)) = this.home_press.as_ref() else { return };
                        if ev.pressed_button != Some(MouseButton::Left) {
                            this.home_press = None;
                            return;
                        }
                        let (dx, dy) = (f32::from(ev.position.x - at.x), f32::from(ev.position.y - at.y));
                        if dx * dx + dy * dy > 36.0 {
                            let path = path.clone();
                            this.home_press = None;
                            crate::ops::drag_paths_out(recent_drag_paths(&path, &this.recent_selected));
                        }
                    }))
                    // a right click: the item selected and Windows' menu for it (copy, delete, Open with, Properties…), issue 440
                    .on_mouse_down(MouseButton::Right, {
                        let target = target.clone();
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.home_selected = Some(target.clone());
                            this.home_tile = None;
                            cx.notify();
                            // Settings › "rustyfiles' menu on Recent items" (issue 594): its own menu, as on any item of a folder
                            if crate::settings::home_recent_own_menu() {
                                this.show_context_menu(false, window, cx);
                                return;
                            }
                            let path = target.clone();
                            #[cfg(windows)]
                            let shift = unsafe {
                                windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(windows::Win32::UI::Input::KeyboardAndMouse::VK_SHIFT.0 as i32) < 0
                            };
                            #[cfg(not(windows))]
                            let shift = false;
                            // Below Windows' own rows, "Remove from recent items" (issue 2360): it takes the item off Home's
                            // list only; the file and Windows' own recent items are left alone.
                            // and "Open file location": the folder a recent file is in, which Windows' menu doesn't offer (Discord, 2026-12-14)
                            let extra = vec![
                                rf_win::ctxmenu::ExtraItem { id: 2, label: t!("Dosya konumunu aç").to_string(), enabled: true },
                                rf_win::ctxmenu::ExtraItem { id: 1, label: t!("Son kullanılanlardan kaldır").to_string(), enabled: true },
                            ];
                            let remove_path = path.clone();
                            let (tx, rx) = futures::channel::oneshot::channel::<rf_win::ctxmenu::MenuOutcome>();
                            rf_win::sta::run(move |owner| {
                                #[cfg(windows)]
                                let pos = {
                                    let mut pt = windows::Win32::Foundation::POINT::default();
                                    unsafe {
                                        let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
                                    }
                                    (pt.x, pt.y)
                                };
                                #[cfg(not(windows))]
                                let pos = (0, 0);
                                let outcome = rf_win::ctxmenu::show_for_one(owner, &path, pos, shift, &extra).unwrap_or_else(|e| {
                                    log::warn!("recent item menu: {e:#}");
                                    rf_win::ctxmenu::MenuOutcome::Dismissed
                                });
                                let _ = tx.send(outcome);
                            });
                            cx.spawn(async move |this, cx| {
                                let outcome = rx.await.unwrap_or(rf_win::ctxmenu::MenuOutcome::Dismissed);
                                if outcome == rf_win::ctxmenu::MenuOutcome::Custom(2) {
                                    let _ = this.update(cx, |v, cx| v.show_location(&remove_path, cx));
                                } else if outcome == rf_win::ctxmenu::MenuOutcome::Custom(1) {
                                    let at = crate::places::now_ms_pub();
                                    cx.update(|cx| crate::settings::update(cx, |s| {
                                        if let Some(e) = s.recent_removed.iter_mut().find(|(q, _)| *q == remove_path) {
                                            e.1 = at;
                                        } else {
                                            s.recent_removed.push((remove_path.clone(), at));
                                        }
                                    }));
                                }
                            })
                            .detach();
                        })
                    })
                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| {
                        this.home_press = None;
                        if this.recent_chk_at.take().is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
                            return;
                        }
                        // as a row of the list (issue 440): a click selects, a double click opens, unless "Open items with a
                        // single click" says otherwise; the Open dialog keeps its own rules below
                        let single = match cx.global::<crate::settings::Settings>().single_click {
                            crate::settings::ClickPref::Never | crate::settings::ClickPref::Home => false,
                            crate::settings::ClickPref::Folders => is_dir,
                            crate::settings::ClickPref::Always => true,
                        };
                        if !this.picking && !single && ev.click_count() < 2 {
                            this.home_selected = Some(target.clone());
                            this.home_tile = None;
                            cx.notify();
                            return;
                        }
                        if is_dir {
                            this.navigate(Location::Path(target.clone()), cx);
                        } else if this.picking {
                            // the Open dialog (on Home, recent files could not be selected, they opened at once): a click shows the file selected in its folder, as a click in the list selects it; a double
                            // click picks it, as in the list
                            if ev.click_count() >= 2 {
                                cx.emit(FolderEvent::Picked(vec![target.clone()]));
                            } else if let (Some(dir), Some(name)) = (target.parent(), target.file_name()) {
                                this.set_reselect(name.to_string_lossy().into_owned());
                                this.navigate(Location::Path(dir.to_path_buf()), cx);
                            }
                        } else {
                            open_in_background(target.clone(), cx);
                        }
                    })),
            );
        }

        // the two filters over the Recent feed: created within, and a size bucket. The feed is not a folder list, so these
        // are chips rather than column headers; both stay while the list is empty because of them.
        let mut when_chips = h_flex().gap_1().items_center().child(div().text_xs().text_color(p.text_secondary).child(t!("Tarih:")));
        for (ix, when) in RecentWhen::ALL.into_iter().enumerate() {
            let on = self.recent_when == when;
            when_chips = when_chips.child(
                div()
                    .id(("recent-when", ix))
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if on { p.text } else { p.text_secondary })
                    .when(on, |d| d.bg(p.selection))
                    .hover(|s| s.bg(p.hover))
                    .child(when.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.recent_when = when;
                        this.recent_selected.clear();
                        cx.notify();
                    })),
            );
        }
        let mut size_chips = h_flex().gap_1().items_center().child(div().text_xs().text_color(p.text_secondary).child(t!("Boyut:")));
        for (ix, size) in RecentSize::ALL.into_iter().enumerate() {
            let on = self.recent_size == size;
            size_chips = size_chips.child(
                div()
                    .id(("recent-size", ix))
                    .px_2()
                    .py_0p5()
                    .rounded_full()
                    .text_xs()
                    .cursor_pointer()
                    .text_color(if on { p.text } else { p.text_secondary })
                    .when(on, |d| d.bg(p.selection))
                    .hover(|s| s.bg(p.hover))
                    .child(size.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.recent_size = size;
                        this.recent_selected.clear();
                        cx.notify();
                    })),
            );
        }

        // the column labels over the feed: only Size sorts, and a click cycles ascending, descending and the feed's own order
        let size_label = match self.recent_sort {
            RecentSort::SizeAsc => format!("{} \u{2191}", t!("Boyut")),
            RecentSort::SizeDesc => format!("{} \u{2193}", t!("Boyut")),
            RecentSort::Opened => t!("Boyut").to_string(),
        };
        let recent_header = h_flex()
            .max_w(px(900.))
            .px_2()
            .gap_3()
            .items_center()
            .text_xs()
            .text_color(p.text_secondary)
            .child(div().w(px(16.)))
            .child(div().w(px(16.)))
            .child(div().w(px(260.)).child(t!("Ad")))
            .child(div().flex_1().min_w_0().child(t!("Yol")))
            .child(
                div()
                    .id("recent-size-sort")
                    .w(px(80.))
                    .flex_shrink_0()
                    .text_right()
                    .cursor_pointer()
                    .hover(|s| s.text_color(p.text))
                    .child(size_label)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recent_sort = match this.recent_sort {
                            RecentSort::Opened => RecentSort::SizeAsc,
                            RecentSort::SizeAsc => RecentSort::SizeDesc,
                            RecentSort::SizeDesc => RecentSort::Opened,
                        };
                        cx.notify();
                    })),
            )
            .child(div().w(px(time_w)).flex_shrink_0().child(t!("Açılma")));

        // the Home page measures its own width (the list's probe isn't drawn here)
        let this = cx.entity();
        let width_probe = canvas(
            move |bounds, window, cx| {
                let changed = this.update(cx, |v, cx| {
                    let changed = v.content_width != bounds.size.width;
                    if changed {
                        v.content_width = bounds.size.width;
                        LAST_CONTENT_WIDTH.with(|w| w.set(bounds.size.width));
                        cx.notify();
                    }
                    changed
                });
                if changed {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full();
        // The page scrolls inside a box of its own so that the scrollbar can lie over it (the page used to have none: `overflow_y_scroll`
        // draws nothing by itself, and the bar was attached to the lists and the Settings page only). Always drawn while the page is
        // taller than the window, as on the Settings page (issue 3175): like it, Home is a page that is a wheel turn away from more,
        // not a list, and a bar that shows only while scrolling says nothing of that. Not when Settings → "Show scrollbar" is off.
        let scrollbar = cx.global::<crate::settings::Settings>().show_scrollbar.then(|| Scrollbar::vertical(&self.home_scroll).id("home-scrollbar").mode(ScrollbarMode::Always));
        div().id("home-page").size_full().relative().child(
        div()
            .id("home")
            .size_full()
            .relative()
            .overflow_y_scroll()
            .track_scroll(&self.home_scroll)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_home_context_menu(ev.position, window, cx);
                }),
            )
            .child(width_probe)
            .child(
                v_flex()
                    .p_6()
                    .gap_4()
                    // what makes the most of rustyfiles, until closed (suggest.rs)
                    .when(crate::suggest::quick_setup_shown(cx), |d| d.child(crate::suggest::quick_setup(p, avail, cx)).child(div().h_2()))
                    .when(shown("quick"), |d| d.child(section(t!("Hızlı Erişim"))).child(pinned_grid).child(div().h_2()))
                    .children(drive_sections)
                    .when(has_devices, |d| d.child(div().h_2()).child(section(t!("Cihazlar"))).child(device_grid))
                    .when(has_network, |d| d.child(div().h_2()).child(section(t!("Ağ konumları"))).child(network_grid))
                    .when(has_tags, |d| d.child(div().h_2()).child(section(t!("Etiketler"))).child(tag_grid))
                    .when(recent_off_note, |d| {
                        d.child(div().h_2()).child(section(t!("Son kullanılanlar"))).child(
                            div().max_w(px(900.)).text_sm().text_color(p.text_secondary).child(t!(
                                "Windows son açılan öğeleri tutmuyor. Burada görmek için Windows Ayarları › Kişiselleştirme › Başlat'ta \"Son açılan öğeleri Başlat'ta, Atlama Listelerinde ve Dosya Gezgini'nde göster\" seçeneğini açın."
                            )),
                        )
                    })
                    .when(has_any_recent, |d| {
                        d.child(div().h_2())
                            .child(
                                h_flex().max_w(px(900.)).items_center().gap_3().child(
                                    h_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .flex_wrap()
                                        .gap_3()
                                        .items_center()
                                        .child(section(t!("Son kullanılanlar")))
                                        .child(when_chips)
                                        .child(size_chips),
                                )
                                .child(
                                    div()
                                        .id("recent-clear")
                                        .flex_shrink_0()
                                        .px_2()
                                        .py_0p5()
                                        .rounded(theme::RADIUS_SM)
                                        .text_xs()
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.hover).text_color(p.text))
                                        .tooltip(|w, cx| {
                                            gpui_kit::component::tooltip::Tooltip::new(t!("Listeyi boşaltır; Windows'un kendi son kullanılanlar listesine dokunulmaz")).build(w, cx)
                                        })
                                        .child(t!("Temizle"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
                                            crate::settings::update(cx, |s| {
                                                s.recent_cleared_ms = now;
                                                s.recent_hidden.clear();
                                            });
                                            this.recent_selected.clear();
                                            cx.notify();
                                        })),
                                ),
                            )
                            .when(!self.recent_selected.is_empty(), |d| {
                                d.child(
                                    h_flex().max_w(px(900.)).gap_3().items_center()
                                        .child(
                                            div()
                                                .id("recent-remove")
                                                .px_2()
                                                .py_0p5()
                                                .rounded(theme::RADIUS_SM)
                                                .text_xs()
                                                .bg(p.accent)
                                                .text_color(p.accent_text)
                                                .cursor_pointer()
                                                .hover(|s| s.bg(p.hover).text_color(p.text))
                                                .child(t!("Listeden kaldır"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let items = selected_removals.clone();
                                                    crate::settings::update(cx, |s| {
                                                        for (path, used_ms) in items {
                                                            s.recent_hidden
                                                                .retain(|h| !(h.path.eq_ignore_ascii_case(&path) && h.used_ms == used_ms));
                                                            s.recent_hidden.push(crate::settings::HiddenRecent { path, used_ms });
                                                        }
                                                        if s.recent_hidden.len() > 2000 {
                                                            let extra = s.recent_hidden.len() - 2000;
                                                            s.recent_hidden.drain(0..extra);
                                                        }
                                                    });
                                                    this.recent_selected.clear();
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .id("recent-sel-clear")
                                                .px_2()
                                                .py_0p5()
                                                .rounded(theme::RADIUS_SM)
                                                .text_xs()
                                                .text_color(p.text_secondary)
                                                .cursor_pointer()
                                                .hover(|s| s.bg(p.hover).text_color(p.text))
                                                .child(t!("Seçimi temizle"))
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.recent_selected.clear();
                                                    cx.notify();
                                                })),
                                        ),
                                )
                            })
                            .child(recent_header)
                            .when(recent_filtered_out, |d| {
                                d.child(div().max_w(px(900.)).text_sm().text_color(p.text_secondary).child(t!("Filtreye uyan öğe yok.")))
                            })
                            .when(has_recent, |d| d.child(recent_list))
                    }),
            ),
        )
        .children(scrollbar)
        .into_any_element()
    }
}

/// Whether `name` is an unfinished HyperDownload file (`.hdpart`, any case); safe for any UTF-8 name.
fn is_hyperdownload_part(name: &str) -> bool {
    let suffix = ".hdpart";
    name.get(name.len().saturating_sub(suffix.len())..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

/// Width of the timestamp column in Home's recent list (issue 450): wide enough for the widest
/// rendered date on a single line (e.g. Korean "2026-11-20 오후 9:28" or 12-hour AM/PM), with a
/// small margin for fractional DPI rounding, never narrower than the stock 130 px and capped so an
/// extreme system date format cannot crowd out the name and path columns. Pure.
fn recent_time_width(widest: f32) -> f32 {
    if !widest.is_finite() {
        return 130.;
    }
    (widest.ceil() + 4.).clamp(130., 260.)
}

/// Returns checked recent-item paths in deterministic sorted order (HashSet iteration is random).
fn sorted_recent_paths(selected: &HashSet<PathBuf>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = selected.iter().cloned().collect();
    paths.sort();
    paths
}

/// Dragging a checked recent row drags the whole checked group; dragging an unchecked row drags
/// only that row.
fn recent_drag_paths(pressed: &Path, selected: &HashSet<PathBuf>) -> Vec<PathBuf> {
    if !selected.is_empty() && selected.contains(pressed) {
        sorted_recent_paths(selected)
    } else {
        vec![pressed.to_path_buf()]
    }
}

/// Checked recent items in list order, deduplicated by target path, carrying each item's `is_dir`.
fn recent_items_with_kind(recent: &[places::Recent], selected: &HashSet<PathBuf>) -> Vec<(PathBuf, bool)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for r in recent {
        if selected.contains(&r.target) && seen.insert(r.target.clone()) {
            out.push((r.target.clone(), r.is_dir));
        }
    }
    out
}

thread_local! {
    /// The width of the list or page last measured in any folder view: where a new one starts (`content_width`).
    static LAST_CONTENT_WIDTH: std::cell::Cell<Pixels> = const { std::cell::Cell::new(px(900.)) };
}

/// Columns for a row of equal cards: as many as fit at `min` width, but enough that none is
/// wider than `max` (all columns share the width evenly).
fn tile_cols(avail: f32, min: f32, max: f32, gap: f32) -> u16 {
    let fit = ((avail + gap) / (min + gap)).floor().max(1.);
    let need = ((avail + gap) / (max + gap)).ceil().max(1.);
    need.min(fit) as u16
}

/// A group of tiles on Home as the arrow keys see it (issue 2072): its grid's columns (1 for the recent list) and, for each tile,
/// what it opens and whether that is a folder.
struct HomeGroup {
    cols: usize,
    items: Vec<(PathBuf, bool)>,
    /// The name each tile shows, in the same order (what typing a few letters looks for).
    names: Vec<String>,
    /// Which section it is (0 Quick Access, 1 to 3 the drives, 4 network places, 5 Recent): the same folder can be in two sections.
    kind: u8,
}

/// The `HomeGroup::kind` of a drive section, by its key.
fn drive_kind(key: &str) -> u8 {
    match key {
        "drives" | "drives_local" => 1,
        "drives_removable" => 2,
        _ => 3,
    }
}

/// How far the page's scroll offset must move so the item `[top, bottom]` lies inside the viewport `[view_top, view_bottom]` with
/// `margin` to spare, the least that does it: 0 when it already does, positive (content moves down) when the item is above the
/// view, negative when below. An item taller than the view is lined up by its top.
fn reveal_shift(view_top: f32, view_bottom: f32, top: f32, bottom: f32, margin: f32) -> f32 {
    if bottom - top + 2. * margin > view_bottom - view_top || top < view_top + margin {
        view_top + margin - top
    } else if bottom > view_bottom - margin {
        view_bottom - margin - bottom
    } else {
        0.
    }
}

/// Drawn inside the selected tile of Home: once an arrow key has moved the selection (`home_reveal`) it reads where the tile is
/// and scrolls the page the least that shows it whole. Home's scroll box is plain `overflow_y_scroll`, which never follows a
/// selection by itself, so the selection used to run off the window.
fn home_reveal_probe(view: Entity<FolderView>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let moved = view.update(cx, |v, _| {
                v.home_tile_h = f32::from(bounds.size.height);
                let Some(to_top) = v.home_reveal.take() else { return false };
                let (offset, area) = (v.home_scroll.offset(), v.home_scroll.bounds());
                let y = if to_top {
                    0.
                } else {
                    f32::from(offset.y)
                        + reveal_shift(f32::from(area.top()), f32::from(area.bottom()), f32::from(bounds.top()), f32::from(bounds.bottom()), 8.)
                };
                let moved = (y - f32::from(offset.y)).abs() > 0.5;
                log::debug!(
                    "home reveal: tile y {:.0}..{:.0}, view y {:.0}..{:.0}, scroll {:.0} -> {:.0}",
                    f32::from(bounds.top()), f32::from(bounds.bottom()), f32::from(area.top()), f32::from(area.bottom()), f32::from(offset.y), y
                );
                if moved {
                    v.home_scroll.set_offset(point(offset.x, px(y)));
                }
                moved
            });
            if moved {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HomeMove {
    Left,
    Right,
    Up,
    Down,
    /// Home: the first tile.
    First,
    /// End: the last tile.
    Last,
    /// Page Up and Page Down: a page of rows up or down.
    PageUp,
    PageDown,
}

/// Where Home, End, Page Up and Page Down go on Home, and the arrows (`home_step`): the first tile; the last; a page of `rows` rows up
/// or down, by the same rule as the arrow key (the column kept where the row has it), stopping on the last or first row.
fn home_jump(groups: &[(usize, usize)], at: Option<(usize, usize)>, step: HomeMove, rows: usize) -> Option<(usize, usize)> {
    let filled = |g: usize| groups.get(g).is_some_and(|&(_, len)| len > 0);
    match step {
        HomeMove::First => (0..groups.len()).find(|&g| filled(g)).map(|g| (g, 0)),
        HomeMove::Last => (0..groups.len()).rev().find(|&g| filled(g)).map(|g| (g, groups[g].1 - 1)),
        HomeMove::PageDown | HomeMove::PageUp => {
            let one = if step == HomeMove::PageDown { HomeMove::Down } else { HomeMove::Up };
            let mut at = at;
            for _ in 0..rows.max(1) {
                let next = home_step(groups, at, one)?;
                if Some(next) == at {
                    break;
                }
                at = Some(next);
            }
            at
        }
        _ => home_step(groups, at, step),
    }
}

/// How many rows Page Up and Page Down move on Home: what a view of `view_h` shows of tiles `tile_h` tall and a gap of 8 between,
/// less one, so that the row the key left stays in sight; at least 1. (A tile not yet drawn: 56.) Pure.
fn home_page_rows(view_h: f32, tile_h: f32) -> usize {
    let pitch = if tile_h > 1. { tile_h } else { 56. } + 8.;
    ((view_h / pitch).floor() as usize).saturating_sub(1).max(1)
}

/// The tile a few typed letters find on Home: the first, after `at` (the selected one) when `fresh` letters begin a new search and at
/// it while they add to one, whose name starts with `needle` (names and needle both case-folded); repeating one letter goes on to
/// the next tile with it, as in a folder. Wraps round the end. Pure.
fn home_find(names: &[Vec<String>], at: Option<(usize, usize)>, needle: &str, fresh: bool) -> Option<(usize, usize)> {
    let flat: Vec<(usize, usize)> = names.iter().enumerate().flat_map(|(g, n)| (0..n.len()).map(move |i| (g, i))).collect();
    let first = needle.chars().next()?;
    let single_repeat = needle.chars().count() > 1 && needle.chars().all(|c| c == first);
    let needle = if single_repeat { first.to_string() } else { needle.to_string() };
    let here = at.and_then(|a| flat.iter().position(|&f| f == a));
    let start = match here {
        Some(h) if fresh || single_repeat => h + 1,
        Some(h) => h,
        None => 0,
    };
    (0..flat.len()).map(|k| flat[(start + k) % flat.len()]).find(|&(g, i)| names[g][i].starts_with(&needle))
}

/// Where an arrow key goes on Home (issue 2072), as in the grouped Grid (`grid_vertical`): Left and Right to the tile before or
/// after, across groups; Up and Down to the same column of the row above or below, across a group's title, or that row's last tile
/// when it is shorter. `groups` holds each group's columns and tile count, `at` the (group, tile) selected; with none, the first
/// tile for Right and Down and the last for Left and Up. None when Home has no tiles.
fn home_step(groups: &[(usize, usize)], at: Option<(usize, usize)>, step: HomeMove) -> Option<(usize, usize)> {
    let filled = |g: usize| groups.get(g).is_some_and(|&(_, len)| len > 0);
    let cols = |g: usize| groups[g].0.max(1);
    let Some((g, i)) = at.filter(|&(g, i)| filled(g) && i < groups[g].1) else {
        return match step {
            HomeMove::Right | HomeMove::Down | HomeMove::First | HomeMove::PageDown => (0..groups.len()).find(|&g| filled(g)).map(|g| (g, 0)),
            HomeMove::Left | HomeMove::Up | HomeMove::Last | HomeMove::PageUp => (0..groups.len()).rev().find(|&g| filled(g)).map(|g| (g, groups[g].1 - 1)),
        };
    };
    let (len, col) = (groups[g].1, i % cols(g));
    Some(match step {
        HomeMove::Right if i + 1 < len => (g, i + 1),
        HomeMove::Right => (g + 1..groups.len()).find(|&n| filled(n)).map_or((g, i), |n| (n, 0)),
        HomeMove::Left if i > 0 => (g, i - 1),
        HomeMove::Left => (0..g).rev().find(|&n| filled(n)).map_or((g, i), |n| (n, groups[n].1 - 1)),
        HomeMove::Down if (i / cols(g) + 1) * cols(g) < len => (g, (i + cols(g)).min(len - 1)),
        HomeMove::Down => (g + 1..groups.len()).find(|&n| filled(n)).map_or((g, i), |n| (n, col.min(cols(n).min(groups[n].1) - 1))),
        HomeMove::Up if i >= cols(g) => (g, i - cols(g)),
        HomeMove::Up => (0..g).rev().find(|&n| filled(n)).map_or((g, i), |n| {
            let start = (groups[n].1 - 1) / cols(n) * cols(n);
            (n, start + col.min(groups[n].1 - start - 1))
        }),
        // (the jumps are `home_jump`'s: only the arrows come here)
        HomeMove::First | HomeMove::Last | HomeMove::PageUp | HomeMove::PageDown => (g, i),
    })
}

#[cfg(test)]
mod tile_tests {
    use std::collections::HashSet;
    use std::path::{Path, PathBuf};

    fn recent_entry(target: &str, is_dir: bool) -> crate::places::Recent {
        crate::places::Recent {
            name: target.to_string(),
            target: PathBuf::from(target),
            used_ms: 0,
            is_dir,
            size: None,
            created_ms: None,
        }
    }

    #[test]
    fn sorted_recent_paths_is_deterministic() {
        let mut selected = HashSet::new();
        selected.insert(PathBuf::from("c.txt"));
        selected.insert(PathBuf::from("a.txt"));
        selected.insert(PathBuf::from("b.txt"));
        assert_eq!(
            super::sorted_recent_paths(&selected),
            vec![PathBuf::from("a.txt"), PathBuf::from("b.txt"), PathBuf::from("c.txt")]
        );
    }

    #[test]
    fn recent_drag_paths_uses_checked_group_only_when_pressed_is_checked() {
        let mut selected = HashSet::new();
        selected.insert(PathBuf::from("b.txt"));
        selected.insert(PathBuf::from("a.txt"));

        assert_eq!(
            super::recent_drag_paths(Path::new("b.txt"), &selected),
            vec![PathBuf::from("a.txt"), PathBuf::from("b.txt")]
        );
        assert_eq!(
            super::recent_drag_paths(Path::new("c.txt"), &selected),
            vec![PathBuf::from("c.txt")]
        );
        assert_eq!(
            super::recent_drag_paths(Path::new("a.txt"), &HashSet::new()),
            vec![PathBuf::from("a.txt")]
        );
    }

    #[test]
    fn recent_items_with_kind_preserves_order_and_deduplicates() {
        let recent = vec![
            recent_entry("b.txt", false),
            recent_entry("folder", true),
            recent_entry("b.txt", false),
            recent_entry("skip.txt", false),
            recent_entry("a.txt", false),
        ];
        let selected: HashSet<PathBuf> = [PathBuf::from("a.txt"), PathBuf::from("b.txt"), PathBuf::from("folder")]
            .into_iter()
            .collect();

        assert_eq!(
            super::recent_items_with_kind(&recent, &selected),
            vec![
                (PathBuf::from("b.txt"), false),
                (PathBuf::from("folder"), true),
                (PathBuf::from("a.txt"), false),
            ]
        );
    }

    /// An arrow key must bring the selected tile fully into view with the least scrolling.
    #[test]
    fn reveal_shift_scrolls_the_least() {
        use super::reveal_shift as shift;
        assert_eq!(shift(100., 500., 200., 250., 8.), 0., "already inside: stays");
        assert_eq!(shift(100., 500., 440., 498., 8.), -6., "below the edge: its bottom comes to the margin");
        assert_eq!(shift(100., 500., 520., 570., 8.), -78., "below the view");
        assert_eq!(shift(100., 500., 90., 140., 8.), 18., "above the edge: its top comes to the margin");
        assert_eq!(shift(100., 500., 20., 70., 8.), 88., "above the view");
        assert_eq!(shift(100., 500., 108., 160., 8.), 0., "exactly on the margin");
        assert_eq!(shift(100., 150., 300., 400., 8.), -192., "taller than the view: lined up by its top");
    }

    /// The arrow keys on Home (issue 2072): pinned folders in 3 columns (5 tiles), drives in 2 (3 tiles), the recent list (2 rows).
    #[test]
    fn the_arrow_keys_walk_homes_tiles() {
        use super::{HomeMove::*, home_step as step};
        let g = [(3, 5), (2, 3), (1, 2)];
        assert_eq!(step(&g, None, Down), Some((0, 0)), "nothing selected yet: the first tile");
        assert_eq!(step(&g, None, Up), Some((2, 1)), "or the last");
        assert_eq!(step(&g, Some((0, 0)), Right), Some((0, 1)));
        assert_eq!(step(&g, Some((0, 4)), Right), Some((1, 0)), "past a group's last tile: the next group's first");
        assert_eq!(step(&g, Some((1, 0)), Left), Some((0, 4)));
        assert_eq!(step(&g, Some((0, 0)), Left), Some((0, 0)), "the first tile stays");
        assert_eq!(step(&g, Some((2, 1)), Right), Some((2, 1)), "the last too");
        assert_eq!(step(&g, Some((0, 1)), Down), Some((0, 4)), "the same column of the row below");
        assert_eq!(step(&g, Some((0, 2)), Down), Some((0, 4)), "or its last tile when it is shorter");
        assert_eq!(step(&g, Some((0, 4)), Down), Some((1, 1)), "across a group's title");
        assert_eq!(step(&g, Some((0, 3)), Down), Some((1, 0)));
        assert_eq!(step(&g, Some((1, 2)), Up), Some((1, 0)));
        assert_eq!(step(&g, Some((1, 1)), Up), Some((0, 4)), "into the previous group's last row");
        assert_eq!(step(&g, Some((1, 0)), Up), Some((0, 3)));
        assert_eq!(step(&g, Some((1, 2)), Down), Some((2, 0)), "the recent list is one column");
        assert_eq!(step(&g, Some((2, 0)), Down), Some((2, 1)));
        assert_eq!(step(&g, Some((2, 0)), Up), Some((1, 2)));
        assert_eq!(step(&g, Some((0, 1)), Up), Some((0, 1)), "the top row stays");
        assert_eq!(step(&[(3, 0), (1, 2)], None, Down), Some((1, 0)), "an empty group is passed over");
        assert_eq!(step(&[], None, Down), None, "Home without tiles");
    }

    /// Home, End, Page Up and Page Down on Home.
    #[test]
    fn home_end_and_the_pages_on_home() {
        use super::{HomeMove::*, home_jump as jump, home_page_rows};
        let g = [(3, 5), (2, 3), (1, 2)];
        assert_eq!(jump(&g, Some((1, 1)), First, 4), Some((0, 0)));
        assert_eq!(jump(&g, Some((0, 0)), Last, 4), Some((2, 1)));
        assert_eq!(jump(&[(3, 0), (1, 2), (1, 0)], None, Last, 4), Some((1, 1)), "empty groups are passed over");
        assert_eq!(jump(&[(3, 0)], None, First, 4), None, "no tiles");
        // a page is `rows` steps of the arrow key: the column is kept where the row has it
        assert_eq!(jump(&g, Some((0, 0)), PageDown, 2), Some((1, 0)), "(0,0) down is (0,3), then the next group");
        assert_eq!(jump(&g, Some((0, 1)), PageDown, 1), Some((0, 4)));
        assert_eq!(jump(&g, Some((0, 0)), PageDown, 99), Some((2, 1)), "stops on the last row");
        assert_eq!(jump(&g, Some((2, 1)), PageDown, 3), Some((2, 1)), "and stays there");
        assert_eq!(jump(&g, Some((2, 1)), PageUp, 3), Some((1, 0)));
        assert_eq!(jump(&g, Some((0, 4)), PageUp, 99), Some((0, 1)), "the first row, in its column");
        assert_eq!(jump(&g, None, PageDown, 1), Some((0, 0)), "nothing selected: the first tile");
        assert_eq!(jump(&g, Some((0, 0)), Down, 5), Some((0, 3)), "the plain moves are the arrows'");
        assert_eq!(home_page_rows(345., 56.), 4);
        assert_eq!(home_page_rows(345., 0.), 4, "a tile not drawn yet: the usual height");
        assert_eq!(home_page_rows(40., 56.), 1, "never less than a row");
    }

    /// Letters typed on Home look a tile up by its name.
    #[test]
    fn typed_letters_find_a_tile_on_home() {
        use super::home_find;
        let names: Vec<Vec<String>> = [vec!["desktop", "downloads", "documents"], vec!["windows (c:)", "data (d:)"], vec!["draft.txt"]]
            .iter()
            .map(|g| g.iter().map(|s| s.to_string()).collect())
            .collect();
        assert_eq!(home_find(&names, None, "d", true), Some((0, 0)), "nothing selected: the first");
        assert_eq!(home_find(&names, Some((0, 0)), "d", true), Some((0, 1)), "a new search goes on after the selected tile");
        assert_eq!(home_find(&names, Some((0, 0)), "do", false), Some((0, 1)), "typing on narrows from the selected one");
        assert_eq!(home_find(&names, Some((0, 1)), "dd", true), Some((0, 2)), "one letter again: the next with it");
        assert_eq!(home_find(&names, Some((2, 0)), "d", true), Some((0, 0)), "wraps round the end");
        assert_eq!(home_find(&names, Some((0, 0)), "w", true), Some((1, 0)));
        assert_eq!(home_find(&names, Some((0, 0)), "x", true), None);
        assert_eq!(home_find(&[], None, "d", true), None);
    }

    #[test]
    fn a_cut_name_keeps_its_extension() {
        use super::split_for_ellipsis as split;
        assert_eq!(split("model v1.2 final.safetensors", false), ("model v1.2 final", ".safetensors"));
        assert_eq!(split("README", false), ("README", ""));
        assert_eq!(split(".gitignore", false), (".gitignore", ""));
        assert_eq!(split("backup.2024", true), ("backup.2024", ""), "a folder");
        assert_eq!(split("Notes. And more words here", false), ("Notes. And more words here", ""), "a dot in a sentence");
    }

    /// A tile's picture is asked for at the pixels its box has on the screen when that is more than the size step's own, and at
    /// those pixels exactly (issue 253).
    #[test]
    fn a_tiles_picture_is_asked_for_at_the_boxs_own_pixels() {
        use super::picture_px;
        use gpui_kit::px;
        assert_eq!(picture_px(128, px(96.), 1.0), 128, "100 %: the step's own");
        assert_eq!(picture_px(128, px(96.), 1.25), 128, "125 %: the box is 120 px, the step's 128 cover it");
        assert_eq!(picture_px(128, px(96.), 1.5), 144);
        assert_eq!(picture_px(128, px(96.), 1.75), 168, "175 %: 168, not 176");
        assert_eq!(picture_px(96, px(60.), 1.75), 105, "a card");
        assert_eq!(picture_px(32, px(20.), 1.75), 35, "the List layout");
    }

    /// A card with all four lines (a file: name, type, size, date) keeps them inside itself, and two cards' texts stand further
    /// apart than two lines of one card: the eye has to see which lines belong together (issue 366).
    #[test]
    fn a_cards_four_lines_fit_and_stand_apart_from_the_next_cards() {
        use super::{CARD_LINE_GAP, GRID_GAP, card_text_margin};
        let margin = card_text_margin();
        assert!(margin >= 4., "{margin} px above and below a card's text");
        let between_cards = 2. * margin + f32::from(GRID_GAP);
        assert!(between_cards >= 4. * CARD_LINE_GAP, "{between_cards} px between two cards' texts, {CARD_LINE_GAP} between two lines");
    }

    #[test]
    fn a_tiles_name_is_as_large_as_the_lists_and_the_tile_grows_with_it() {
        use super::{TILE_NAME_LINE, tile_name_line, tile_row_h};
        assert_eq!(tile_name_line(12.), TILE_NAME_LINE, "File Explorer's measures: as before");
        assert_eq!(tile_name_line(14.), 19., "the list's 14 px");
        assert_eq!(tile_name_line(15.68), 21., "the larger text size");
        assert_eq!(tile_name_line(10.5), TILE_NAME_LINE, "never lower than before");
        assert_eq!(tile_row_h(150., 0, TILE_NAME_LINE), 150., "lines of 16 px: the row as measured");
        assert_eq!(tile_row_h(150., 0, 19.), 156., "two lines 3 px higher each");
        assert_eq!(tile_row_h(150., 1, 19.), 175., "and a third line of 19 px");
    }

    #[test]
    fn a_tile_has_room_for_two_whole_lines_of_its_name_at_every_size() {
        use super::{GRID_SIZES, TILE_NAME_LINE, tile_name_room};
        for size in 0..GRID_SIZES.len() {
            for compact in [false, true] {
                let room = tile_name_room(size, compact);
                assert!(room >= 2. * TILE_NAME_LINE, "size {size}, compact {compact}: {room} px for the name");
            }
        }
    }

    use super::{grid_hover_step, tile_cols};

    #[test]
    fn a_sliced_tile_stays_lit_whichever_order_its_slices_are_told_in() {
        // the pointer moves from the tile's first slice to its second: told "on" before "off", or "off" before "on"
        let one = grid_hover_step(None, 3, true);
        assert_eq!(grid_hover_step(grid_hover_step(one, 3, true), 3, false), Some((3, 1)));
        assert_eq!(grid_hover_step(grid_hover_step(one, 3, false), 3, true), Some((3, 1)));
        // onto another tile: the old one's late "off" does not put the new one out
        assert_eq!(grid_hover_step(grid_hover_step(one, 4, true), 3, false), Some((4, 1)));
        // off its last slice: nothing lit
        assert_eq!(grid_hover_step(one, 3, false), None);
    }

    #[test]
    fn cards_stay_between_min_and_max_and_equal() {
        for avail in [300f32, 600., 893., 1000., 1400., 2000.] {
            for (min, max) in [(140f32, 220f32), (240., 340.)] {
                let n = tile_cols(avail, min, max, 12.) as f32;
                let w = (avail - 12. * (n - 1.)) / n;
                assert!(w <= max + 0.01 || n == 1., "{avail}: {n} cols of {w}");
                assert!(w >= min - 0.01 || n == 1., "{avail}: {n} cols of {w}");
            }
        }
        assert_eq!(tile_cols(100., 140., 220., 12.), 1); // narrow: one column
    }

    /// Grouping by year / month puts the newest first; a key the entry can't give (tag, folder)
    /// comes from the caller, and without it everything is one group.
    #[test]
    fn calendar_and_extra_groups() {
        use super::{GroupBy, Row, compute_view};
        use chrono::TimeZone;
        use rf_core::{Entry, EntryKind, entry::Filter, sort::SortSpec};
        let at = |y: i32, m: u32, d: u32| chrono::Local.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp_millis();
        let entries = vec![
            Entry::new("eski.txt", EntryKind::File, 1, at(2024, 3, 5), 0, 0),
            Entry::new("yeni.txt", EntryKind::File, 1, at(2026, 11, 11), 0, 0),
            Entry::new("ekim.txt", EntryKind::File, 1, at(2026, 10, 2), 0, 0),
        ];
        let headers = |g: GroupBy, extra: super::Extra| -> Vec<(String, usize)> {
            compute_view(&entries, &Filter::default(), SortSpec::default(), rf_core::SortThen::NONE, g, extra)
                .rows
                .iter()
                .filter_map(|r| match r {
                    Row::Header(l, n) => Some((l.to_string(), *n)),
                    Row::Item(_) => None,
                })
                .collect()
        };
        assert_eq!(headers(GroupBy::Year, None), vec![("2026".to_string(), 2), ("2024".to_string(), 1)]);
        let months = headers(GroupBy::Month, None);
        assert_eq!(months.len(), 3);
        assert!(months[0].0.ends_with("2026") && months[1].0.ends_with("2026") && months[2].0.ends_with("2024"), "{months:?}");
        assert_ne!(months[0].0, months[1].0);
        assert_eq!(headers(GroupBy::Day, None).len(), 3);
        // the first entry has a tag, the others none
        let tag = |i: u32| if i == 0 { (0, "Kırmızı".to_string()) } else { (u32::MAX, "Etiketsiz".to_string()) };
        assert_eq!(headers(GroupBy::Tag, Some(&tag)), vec![("Kırmızı".to_string(), 1), ("Etiketsiz".to_string(), 2)]);
        assert_eq!(headers(GroupBy::Tag, None).len(), 1);
        // every group has an index of its own, kept in folder layouts
        for (i, (g, _)) in GroupBy::ALL.iter().enumerate() {
            assert_eq!((g.index() as usize, GroupBy::from_index(i as u8)), (i, *g));
        }
        assert_eq!(GroupBy::from_index(200), GroupBy::None);
    }

    /// Filtering the cached sort order gives exactly what sorting the filtered entries gives.
    #[test]
    fn filtering_the_sorted_order_matches_a_full_sort() {
        use super::{GroupBy, compute_view, view_from_sorted};
        use rf_core::{Entry, EntryKind, entry::Filter, sort::{SortKey, SortSpec}};
        let names = ["Rapor 10.pdf", "rapor 2.pdf", "Çizim.png", "notlar.txt", ".gizli", "Proje", "ışık.svg", "RAPOR eski.docx", "a", "b10", "b9"];
        let entries: Vec<Entry> = names
            .iter()
            .enumerate()
            .map(|(i, n)| Entry::new(n, if *n == "Proje" { EntryKind::Dir } else { EntryKind::File }, (i as u64 * 37) % 11, i as i64, 0, 0))
            .collect();
        for key in [SortKey::Name, SortKey::Size, SortKey::Modified] {
            let sort = SortSpec { key, ..Default::default() };
            let base = compute_view(&entries, &Filter::default(), sort, rf_core::SortThen::NONE, GroupBy::None, None);
            for q in ["", "rapor", "R", "ı", "zzz"] {
                for dot_hidden in [false, true] {
                    let f = Filter { query: q.into(), dot_hidden, ..Default::default() };
                    let full = compute_view(&entries, &f, sort, rf_core::SortThen::NONE, GroupBy::None, None);
                    let fast = view_from_sorted(&entries, base.sorted.clone(), &f, sort, rf_core::SortThen::NONE, GroupBy::None, None);
                    assert_eq!(full.visible, fast.visible, "{key:?} {q:?}");
                }
            }
        }
    }

    /// Shell items (a connected phone, issue 1084) sort, group and filter on all five entry keys, including Date created when the
    /// device supplies `PKEY_DateCreated` and undated fallback when it does not.
    #[test]
    fn shell_entries_sort_group_and_filter_with_creation_dates() {
        use super::{GroupBy, Row, compute_view};
        use chrono::TimeZone;
        use rf_core::{Entry, EntryKind, entry::Filter, sort::{SortDir, SortKey, SortSpec}};
        let at = |y: i32, m: u32, d: u32| chrono::Local.with_ymd_and_hms(y, m, d, 12, 0, 0).unwrap().timestamp_millis();
        let today = chrono::Local::now().timestamp_millis();
        let entries = vec![
            Entry::new("Camera", EntryKind::Dir, 0, at(2025, 1, 10), 0, 0),
            Entry::new("IMG_0002.jpg", EntryKind::File, 4_200_000, at(2026, 5, 2), today, 0),
            Entry::new("IMG_0001.jpg", EntryKind::File, 1_800_000, at(2026, 6, 1), at(2024, 2, 1), 0),
            Entry::new("VID_0003.mp4", EntryKind::File, 9_500_000, at(2026, 4, 1), 0, 0),
        ];
        // Ungrouped sort by Date created newest first: folders first, then newest created, then undated
        let by_created = SortSpec { key: SortKey::Created, dir: SortDir::Desc, ..Default::default() };
        let ungrouped = compute_view(&entries, &Filter::default(), by_created, rf_core::SortThen::NONE, GroupBy::None, None);
        let ungrouped_names: Vec<&str> = ungrouped.visible.iter().map(|&i| &*entries[i as usize].name).collect();
        assert_eq!(ungrouped_names, ["Camera", "IMG_0002.jpg", "IMG_0001.jpg", "VID_0003.mp4"]);

        // Grouped by Date created: Today (IMG_0002), Older (IMG_0001), Undated (Camera before VID_0003)
        let view = compute_view(&entries, &Filter::default(), by_created, rf_core::SortThen::NONE, GroupBy::Created, None);
        let ordered: Vec<&str> = view.visible.iter().map(|&i| &*entries[i as usize].name).collect();
        assert_eq!(ordered, ["IMG_0002.jpg", "IMG_0001.jpg", "Camera", "VID_0003.mp4"]);
        let groups: Vec<(String, usize)> = view
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Header(l, n) => Some((l.to_string(), *n)),
                Row::Item(_) => None,
            })
            .collect();
        // Today (IMG_0002), Older (IMG_0001), Undated (Camera + VID_0003 whose created_ms is 0)
        assert_eq!(groups.len(), 3, "{groups:?}");
        assert_eq!(groups[0].1, 1);
        assert_eq!(groups[1].1, 1);
        assert_eq!(groups[2].1, 2);

        // Name filter on top of Modified sort
        let filter = Filter { query: "img".into(), ..Default::default() };
        let by_mod = SortSpec { key: SortKey::Modified, dir: SortDir::Desc, ..Default::default() };
        let filtered = compute_view(&entries, &filter, by_mod, rf_core::SortThen::NONE, GroupBy::None, None);
        let names: Vec<&str> = filtered.visible.iter().map(|&i| &*entries[i as usize].name).collect();
        assert_eq!(names, ["IMG_0001.jpg", "IMG_0002.jpg"]);
    }

    #[test]
    fn the_location_column_keeps_the_width_it_was_dragged_to() {
        use super::{location_fit_width, location_width_now};
        // issue 2417: no drag yet, so the automatic share of the free width holds
        assert_eq!(location_width_now(None, 0, 300.), 300.);
        // a width the user dragged it to holds over the automatic share
        assert_eq!(location_width_now(None, 420, 300.), 420.);
        // while the divider is in the hand the live width wins over both
        assert_eq!(location_width_now(Some(250.), 420, 300.), 250.);
        // issue 3738: fitting adds the cell padding and a little air to the widest path shown
        assert_eq!(location_fit_width(200.), 228);
        // and stays inside the range the divider can be dragged to
        assert_eq!(location_fit_width(0.), 70);
        assert_eq!(location_fit_width(2000.), 1000);
    }

    #[test]
    fn a_phone_item_under_the_cursor_is_acted_on_when_nothing_is_marked() {
        // a phone's item has no path: Delete, F8 and Shift+Del reach it through its place in the shell list (`selection_shell`)
        use std::collections::HashSet;
        let none: HashSet<u32> = HashSet::new();
        let marked: HashSet<u32> = [5, 2].into_iter().collect();
        let shown = [5, 3, 2];
        assert_eq!(super::acted_on_of(&none, true, Some(3), &shown), vec![3]);
        assert_eq!(super::acted_on_of(&none, false, Some(3), &shown), Vec::<u32>::new());
        assert_eq!(super::acted_on_of(&none, true, None, &shown), Vec::<u32>::new());
        assert_eq!(super::acted_on_of(&marked, true, Some(3), &shown), vec![5, 2], "in the list's order");
        assert_eq!(super::acted_on_of(&marked, false, Some(3), &shown), vec![5, 2]);
        // (issue 4444) numbered files read as 1, 10, 100, 11, 2 and shown as 1, 2, 10, 11, 100: a rename takes the shown order
        let read_order: HashSet<u32> = [0, 1, 2, 3, 4].into_iter().collect();
        assert_eq!(super::acted_on_of(&read_order, false, None, &[0, 4, 1, 3, 2]), vec![0, 4, 1, 3, 2]);
        // a marked entry the filter hides comes after the shown ones
        let with_hidden: HashSet<u32> = [7, 2, 9].into_iter().collect();
        assert_eq!(super::acted_on_of(&with_hidden, false, None, &[9, 1, 2]), vec![9, 2, 7]);
    }

    #[test]
    fn shell_layout_keys_and_item_paths() {
        use super::{Location, columns_walk_continues, own_layout_key, shell_items_have_paths, tags_col_shown, typing_starts_search, up_reselect_name};
        use rf_win::shellfolder::ShellChild;
        use std::path::PathBuf;

        let dcim = Location::Shell { parsing: r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone\SID-1\{0009}".into(), name: "DCIM".into() };
        let cam = Location::Shell { parsing: r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone\SID-1\{0009}\{003B}".into(), name: "Camera".into() };
        assert_eq!(own_layout_key(&cam), Some(PathBuf::from(r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone\SID-1\{0009}\{003B}")));
        assert_eq!(own_layout_key(&Location::Shell { parsing: String::new(), name: String::new() }), None);
        assert_eq!(own_layout_key(&Location::Path(PathBuf::from(r"C:\Photos"))), Some(PathBuf::from(r"C:\Photos")));
        assert_eq!(own_layout_key(&Location::Home), None);
        assert_eq!(own_layout_key(&Location::Search { root: PathBuf::from(r"C:\Photos"), query: "jpg".into() }), None);

        // Columns view stays on while walking down and up a phone's folder tree, and ends when jumping elsewhere
        let (dcim_k, cam_k) = (own_layout_key(&dcim), own_layout_key(&cam));
        assert!(columns_walk_continues(dcim_k.as_deref(), cam_k.as_deref()));
        assert!(columns_walk_continues(cam_k.as_deref(), dcim_k.as_deref()));
        assert!(!columns_walk_continues(cam_k.as_deref(), Some(std::path::Path::new(r"C:\Photos"))));
        assert!(!columns_walk_continues(cam_k.as_deref(), None));

        // Going up in a shell tree reselects the folder left behind (from its resolved shell title or its location name)
        let unnamed_dcim = Location::Shell { parsing: r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone\SID-1\{0009}".into(), name: String::new() };
        let storage = Location::Shell { parsing: r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\\?\usb#phone\SID-1".into(), name: String::new() };
        assert_eq!(up_reselect_name(&cam, &unnamed_dcim, Some("Camera")), Some("Camera".into()));
        assert_eq!(up_reselect_name(&cam, &unnamed_dcim, None), Some("Camera".into()));
        assert_eq!(up_reselect_name(&unnamed_dcim, &storage, Some("DCIM")), Some("DCIM".into()));
        assert_eq!(up_reselect_name(&storage, &Location::Home, Some("Internal shared storage")), None);

        // Both typing modes ("search box" and "filter bar") open the filter strip in shell folders
        assert_eq!(typing_starts_search(true, false, true, false, false), Some(true));
        assert_eq!(typing_starts_search(false, true, true, false, false), Some(false));
        assert_eq!(typing_starts_search(true, false, false, true, false), Some(false));
        assert_eq!(typing_starts_search(false, true, false, true, false), Some(false));
        assert_eq!(typing_starts_search(false, false, false, true, false), None);
        assert_eq!(typing_starts_search(true, true, false, true, true), None);
        assert_eq!(typing_starts_search(true, true, false, false, false), None);

        let mtp_item = ShellChild { name: "IMG_1.jpg".into(), parsing: "::{x}\\1".into(), is_folder: false, fs_path: None, size: Some(1), modified_ms: Some(1), created_ms: None };
        assert!(!shell_items_have_paths(&[]));
        assert!(!shell_items_have_paths(std::slice::from_ref(&mtp_item)));
        let disk_backed = ShellChild { fs_path: Some(PathBuf::from(r"C:\Users\me\Pictures\IMG_1.jpg")), ..mtp_item.clone() };
        assert!(shell_items_have_paths(&[mtp_item, disk_backed]));

        // `auto_cols` sets `tags_any = true` when `location().path()` is `None`; shell folders still hide the File tag column
        assert!(!tags_col_shown(true, false, cam.path().is_some(), true));
        assert!(tags_col_shown(true, false, true, true));
        assert!(!tags_col_shown(true, false, true, false));
        assert!(!tags_col_shown(true, true, true, true));
    }
}

/// Key under which a folder keeps its own layout and Details columns (`layouts.json`, `folder-columns.json`; issue 1084).
fn own_layout_key(loc: &Location) -> Option<PathBuf> {
    match loc {
        Location::Path(p) => Some(p.clone()),
        Location::Shell { parsing, .. } if !parsing.is_empty() => Some(PathBuf::from(parsing)),
        _ => None,
    }
}

fn columns_walk_continues(was: Option<&Path>, now: Option<&Path>) -> bool {
    match (was, now) {
        (Some(was), Some(now)) => was.starts_with(now) || now.starts_with(was),
        _ => false,
    }
}

/// Settings → `this_pc_opens_home`: is `to` a place that goes to Home instead (This PC itself; a phone or other folder under it
/// stays)? Pure; Home is not This PC, so a redirect cannot loop.
fn this_pc_to_home(setting: bool, to: &Location) -> bool {
    setting && to.is_this_pc()
}

fn up_reselect_name(cur: &Location, parent: &Location, shell_title: Option<&str>) -> Option<String> {
    if let Some(p) = cur.path() {
        return p.file_name().map(|n| n.to_string_lossy().into_owned());
    }
    match (cur, parent) {
        (Location::Shell { name, .. }, Location::Shell { .. }) => {
            shell_title.filter(|s| !s.is_empty()).map(str::to_owned).or_else(|| (!name.is_empty()).then(|| name.clone()))
        }
        _ => None,
    }
}

/// Where typing in the file list sends its first character (`Some(true)` = search box, `Some(false)` = filter strip, `None` =
/// typeahead selection). A shell folder such as a connected phone has no recursive path search, so both typing modes open the
/// filter strip there instead of falling back to typeahead (issue 1084).
fn typing_starts_search(to_search: bool, to_filter: bool, has_path: bool, in_shell: bool, picking: bool) -> Option<bool> {
    if picking || (!to_search && !to_filter) || (!has_path && !in_shell) {
        return None;
    }
    Some(to_search && !in_shell)
}

/// The entry numbers a command acts on, in the order the list shows them (`visible`): the marked ones, else (`cursor_acts`: Total
/// Commander's keys, the list has the keyboard) the one under the cursor. Marked entries the list does not show (filtered out) come
/// after, in the order they were read. Pure.
///
/// WHY the shown order (issue 4444): the entries were in the order the folder was read, which NTFS gives letter by letter
/// ("1, 10, 100, 101, 11"), so a batch rename of numbered files numbered them in that order instead of the list's 1, 2, 3, as
/// Explorer does.
fn acted_on_of(selected: &HashSet<u32>, cursor_acts: bool, under_cursor: Option<u32>, visible: &[u32]) -> Vec<u32> {
    if selected.is_empty() {
        return if cursor_acts { under_cursor.into_iter().collect() } else { Vec::new() };
    }
    let mut v: Vec<u32> = visible.iter().copied().filter(|i| selected.contains(i)).collect();
    if v.len() < selected.len() {
        let shown: HashSet<u32> = v.iter().copied().collect();
        let mut rest: Vec<u32> = selected.iter().copied().filter(|i| !shown.contains(i)).collect();
        rest.sort_unstable();
        v.extend(rest);
    }
    v
}

fn shell_items_have_paths(items: &[rf_win::shellfolder::ShellChild]) -> bool {
    items.iter().any(|c| c.fs_path.is_some())
}

/// Whether the Details `File tag` column applies here: only in a disk folder where at least one item has a tag (shell folders have
/// `dir.is_none()` in `auto_cols`, which left `tags_any` true and exposed a dead Tag column header on phones and Network; issue 1084).
fn tags_col_shown(pref_on: bool, is_search: bool, has_path: bool, tags_any: bool) -> bool {
    pref_on && !is_search && has_path && tags_any
}

#[cfg(test)]
mod this_pc_home_tests {
    use super::this_pc_to_home;
    use rf_core::Location;

    #[test]
    fn only_this_pc_itself_goes_home_and_only_when_asked() {
        assert!(this_pc_to_home(true, &Location::this_pc()));
        assert!(!this_pc_to_home(false, &Location::this_pc()), "off by default");
        let phone = Location::Shell { parsing: r"::{20D04FE0-3AEA-1069-A2D8-08002B30309D}\\?\usb#phone".into(), name: "Phone".into() };
        assert!(!this_pc_to_home(true, &phone), "a phone under This PC stays");
        assert!(!this_pc_to_home(true, &Location::Home), "Home is not redirected: no loop");
        assert!(!this_pc_to_home(true, &Location::Path(r"C:\".into())));
    }

    #[test]
    fn up_from_a_drive_root_is_a_redirect_to_home_that_ends_there() {
        let up = Location::Path(r"C:\".into()).parent().unwrap();
        assert!(this_pc_to_home(true, &up));
        assert_eq!(Location::Home.parent(), None, "Up on Home goes nowhere");
    }
}

#[cfg(test)]
mod hyperdownload_name_tests {
    use super::is_hyperdownload_part;

    #[test]
    fn unicode_names_are_safe_and_hyperdownload_suffix_is_case_insensitive() {
        assert!(!is_hyperdownload_part("شارع 28"));
        assert!(!is_hyperdownload_part("الصالون"));
        assert!(is_hyperdownload_part("segment.hdpart"));
        assert!(is_hyperdownload_part("الصالون.HDPART"));
        assert!(!is_hyperdownload_part("x"));
    }
}

/// Files' "Git status" column text.
fn git_label(s: rf_win::git::FileState) -> &'static str {
    use rf_win::git::FileState::*;
    match s {
        Modified => t!("Değiştirildi"),
        Added => t!("Eklendi"),
        Deleted => t!("Silindi"),
        Renamed => t!("Yeniden adlandırıldı"),
        Untracked => t!("İzlenmiyor"),
        Ignored => t!("Yok sayıldı"),
        Conflicted => t!("Çakışma"),
    }
}

fn git_style(s: rf_win::git::FileState) -> (&'static str, Hsla) {
    use rf_win::git::FileState::*;
    let c = |x: u32| -> Hsla { rgb(x).into() };
    match s {
        Modified => ("M", c(0xFF9F0A)),
        Added => ("A", c(0x30D158)),
        Deleted => ("D", c(0xFF453A)),
        Renamed => ("R", c(0x0A84FF)),
        Untracked => ("U", c(0x8E8E93)),
        Ignored => ("I", c(0x636366)),
        Conflicted => ("!", c(0xFF453A)),
    }
}

/// File name as displayed (extension hidden when the setting says so).
fn shown_name(e: &Entry, ext: ExtDisplay) -> String {
    if e.is_dir() || !ext.hides(&e.ext) {
        e.shown().to_string()
    } else {
        e.name[..e.stem_len()].to_string()
    }
}

/// A folder's watcher could not be started: said in the log, on the thread that tried (never the interface's: this asks the disk).
/// A place that is no folder has nothing to watch and nothing to warn about, it is shown with its error. One way to get there is
/// an argument another program started us with that is no path at all (in a user's log: "Exportación rápida: C:\Users\User\"),
/// which is shown here once Explorer has handed it back (see `run`).
fn watch_failed(path: &std::path::Path, e: &impl std::fmt::Display) {
    if path.is_dir() {
        log::warn!("watch {path:?}: {e}");
    } else {
        log::debug!("watch {path:?}: not a folder ({e})");
    }
}

/// A name as a row shows it, for a name that is not an entry's yet (the new name of a rename under way): the whole name, or
/// without its extension when extensions are hidden and it is a file with one.
fn shown_new_name(name: &str, is_dir: bool, ext: ExtDisplay) -> String {
    if is_dir {
        return name.to_string();
    }
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() && ext.hides(&name[dot + 1..]) => name[..dot].to_string(),
        _ => name.to_string(),
    }
}

/// The name a row shows: the entry's own, or the name it is getting while its rename is under way (`FolderView::renamed`).
pub(crate) fn row_name(e: &Entry, ext: ExtDisplay, renamed: Option<&(Arc<str>, Arc<str>)>) -> String {
    match renamed {
        Some((old, new)) if *e.name == **old => shown_new_name(new, e.is_dir(), ext),
        _ => shown_name(e, ext),
    }
}

/// An error (issue 766), empty folder or empty filter shows a message instead
/// of the list. The scroll handle still has the previous list's bounds.
fn can_marquee(error: bool, visible: usize) -> bool {
    !error && visible > 0
}

/// Where a selection box reaches for a pointer at `pos`: the point itself inside the list's `area` (left, top, right, bottom), the
/// nearest point of the area beyond it; and how far the pointer is past the top (negative) or the bottom (positive) edge.
fn marquee_reach(pos: (f32, f32), area: (f32, f32, f32, f32)) -> ((f32, f32), f32) {
    let (l, t, r, b) = area;
    let over = if pos.1 < t {
        pos.1 - t
    } else if pos.1 > b {
        pos.1 - b
    } else {
        0.
    };
    ((pos.0.clamp(l, r.max(l)), pos.1.clamp(t, b.max(t))), over)
}

/// How fast the list scrolls under a selection box, in px a second, for a pointer `over` px past the top (negative: up) or the
/// bottom edge: quicker the further out, between a walk and a run.
fn marquee_scroll_speed(over: f32) -> f32 {
    if over == 0. {
        return 0.;
    }
    (over.abs() * 12.).clamp(240., 3000.) * over.signum()
}

#[derive(Default)]
struct ColumnReads {
    pending: std::collections::HashMap<PathBuf, u64>,
    generation: u64,
}

impl ColumnReads {
    fn start(&mut self, dir: &Path) -> Option<u64> {
        if self.pending.contains_key(dir) {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        self.pending.insert(dir.to_path_buf(), self.generation);
        Some(self.generation)
    }

    fn invalidate(&mut self) {
        self.pending.clear();
    }

    fn forget(&mut self, dir: &Path) {
        self.pending.remove(dir);
    }

    fn finish(&mut self, dir: &Path, generation: u64) -> bool {
        // A read started before F5 or a folder update must neither fill the cache nor remove a newer read of the same folder.
        if self.pending.get(dir) == Some(&generation) {
            self.pending.remove(dir);
            true
        } else {
            false
        }
    }
}

const COL_W: Pixels = px(250.);
/// The most columns left of the list's own.
const COL_ANCESTORS_MOST: usize = 6;

/// The folders shown as columns left of the list's own, the leftmost first. The leftmost column (`root`, the folder it showed when
/// the columns were last drawn) stays while the list's folder is that folder or lies under it, so a click in any column leaves
/// every column where it is and only the ones to its right change, as in Finder. With always two folders above the list's, a
/// click in a column moved all of them over (issue 319). Anywhere else, and more than `COL_ANCESTORS_MOST` folders under the
/// root, the two folders above the list's.
fn column_ancestors(cur: &Path, root: Option<&Path>) -> Vec<PathBuf> {
    // (the parent first)
    let chain: Vec<&Path> = cur.ancestors().skip(1).filter(|p| !p.as_os_str().is_empty()).collect();
    let usual = chain.len().min(2);
    let keep = match root {
        Some(r) if r == cur => 0,
        Some(r) => chain.iter().position(|p| *p == r).filter(|&i| i < COL_ANCESTORS_MOST).map_or(usual, |i| i + 1),
        None => usual,
    };
    chain[..keep].iter().rev().map(|p| p.to_path_buf()).collect()
}

/// Locks a Columns-view list to vertical scrolling so sideways wheel / touchpad input scrolls
/// only the outer Columns strip and does not also scroll the column under the pointer (issue 4914).
fn restrict_column_scroll(mut list: UniformList) -> UniformList {
    list.style().restrict_scroll_to_axis = Some(true);
    list
}

/// A read-only column (ancestor or next folder) in the columns view.
fn static_column(
    id: ElementId,
    dir: PathBuf,
    list: Option<Arc<Vec<Entry>>>,
    highlight: Option<String>,
    scroll: Option<UniformListScrollHandle>,
    p: &Palette,
    view: Entity<FolderView>,
) -> impl IntoElement {
    let empty_view = view.clone();
    let empty_dir = dir.clone();
    let (menu_view, menu_dir) = (view.clone(), dir.clone());
    // files dropped on the column's own space go into the column's folder (issue 2670)
    let (drop_dir, over_dir, hint_dir) = (dir.clone(), dir.clone(), dir.clone());
    let (drop_color, drop_border) = (p.selection, p.accent);
    let has_rows = list.as_ref().is_some_and(|l| !l.is_empty());
    // (a scrollbar's own id per column: the column's id carries a number or a name)
    let bar_key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        dir.hash(&mut h);
        h.finish() as usize
    };
    let body: AnyElement = match list {
        None => div().p_3().text_xs().text_color(p.text_tertiary).child(t!("Yükleniyor…")).into_any_element(),
        Some(list) if list.is_empty() => div().p_3().text_xs().text_color(p.text_tertiary).child(t!("Boş")).into_any_element(),
        Some(list) => {
            let n = list.len();
            let pal = *p;
            restrict_column_scroll(uniform_list(id.clone(), n, move |range: std::ops::Range<usize>, _, cx: &mut App| {
                // the same name and icon as the current column's rows: hidden extensions stay hidden (issue 242) and the icons are
                // the ones the list uses, not the app's own beside the system's (issues 225, 265)
                let ext = ExtDisplay::from_settings(cx.global::<crate::settings::Settings>());
                // Settings → "Alternating row colors", as in Details; the folder on the path is as dark as a hovered row, so that it
                // still stands out from the shaded rows
                let alternating = cx.global::<crate::settings::Settings>().alternating_rows;
                let single_click = cx.global::<crate::settings::Settings>().single_click;
                let hover = if alternating { pal.stripe_hover() } else { pal.hover };
                // (a folder shows what is in it, as in Details)
                let previews = cx.global::<crate::settings::Settings>().show_thumbnails;
                range
                    .map(|i| {
                        let e = &list[i];
                        let shell_icon = view.update(cx, |v, cx| v.images.update(cx, |c, cx| c.row_picture(&dir, e, previews, cx)));
                        let on = highlight.as_deref() == Some(&*e.name);
                        let cat = view.update(cx, |v, cx| v.images.update(cx, |c, cx| c.entry_category(&dir, e, cx)));
                        let target = dir.join(&*e.name);
                        let drop_path = target.clone();
                        let is_dir = e.is_dir();
                        let view = view.clone();
                        let row = h_flex()
                            .id(("scol", i))
                            .w_full()
                            .h(px(28.))
                            .px_2()
                            .gap_2()
                            .items_center()
                            .rounded(theme::RADIUS_SM)
                            .when(hand_cursor(single_click, is_dir), |d| d.cursor_pointer())
                            // (with Explorer's measures the other columns write as the current one does: 12 px, the folder on the path not
                            // heavier)
                            .map(|d| if crate::settings::explorer_metrics() { d.text_size(px(12.)) } else { d.text_sm() })
                            .when(on, |d| d.bg(hover))
                            .when(on && !crate::settings::explorer_metrics(), |d| d.font_weight(FontWeight::MEDIUM))
                            .when(!on && alternating && i % 2 == 1, |d| d.bg(pal.stripe()))
                            .when(!on, |d| d.hover(|s| s.bg(hover)).text_color(pal.text_secondary))
                            .child(match &shell_icon {
                                Some(im) => img(im.clone()).size(px(16.)).flex_shrink_0().into_any_element(),
                                None => crate::settings::loading_icon(icons::icon_for(cat), px(16.), theme::kind_color(cat, pal.dark), is_dir),
                            })
                            .child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(crate::rtl::display_text(&shown_name(e, ext))))
                            .when(is_dir, |d| d.child(Icon::new(L::ChevronRight).size(px(12.)).text_color(pal.text_tertiary)))
                            // the press is the row's: the list's background under the columns took it as a click on nothing and
                            // cleared the selection, which took this column away before the button came up, and the click was lost
                            // (issue 57: "If I click on one of the folders in the second column, it disappears")
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Right, {
                                let (view, dir, name) = (view.clone(), dir.clone(), e.name.to_string());
                                move |_, window, cx| {
                                    cx.stop_propagation();
                                    view.update(cx, |v, cx| v.menu_in_column(dir.clone(), name.clone(), window, cx));
                                }
                            })
                            // a middle click on a folder opens it in a new tab, as in the list's own column (issue 318)
                            .on_mouse_down(MouseButton::Middle, {
                                let (view, target) = (view.clone(), target.clone());
                                move |_, _, cx| {
                                    if is_dir {
                                        cx.stop_propagation();
                                        view.update(cx, |_, cx| cx.emit(FolderEvent::OpenInNewTab(Location::Path(target.clone()))));
                                    }
                                }
                            })
                            // one click selects the item in its own column, a second one opens it (issues 118 and 319)
                            .on_click({
                                let (dir, name) = (dir.clone(), e.name.to_string());
                                move |ev: &ClickEvent, _, cx| {
                                    let second = is_second_click(ev.click_count());
                                    let ctrl = ev.modifiers().control && cx.global::<crate::settings::Settings>().ctrl_double_new_tab;
                                    view.update(cx, |v, cx| v.column_row_click(dir.clone(), name.clone(), is_dir, second, ctrl, cx));
                                }
                            });
                        file_drop_target(row, drop_path, is_dir, &pal, None).into_any_element()
                    })
                    .collect::<Vec<_>>()
            }))
            .when_some(scroll.clone(), |l, h| l.track_scroll(&h))
            .size_full()
            .p_1()
            .into_any_element()
        }
    };
    div()
        .w(COL_W)
        .flex_shrink_0()
        .h_full()
        .border_r_1()
        .border_color(p.divider)
        // a press on the column's empty space is not the list's: the list's background took it as a click on nothing, cleared the
        // selection, and the column of the selected folder went away under the pointer (issue 140)
        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
            cx.stop_propagation();
            empty_view.update(cx, |v, cx| v.column_empty_press(empty_dir.clone(), ev, window, cx));
        })
        // a right click there shows that folder's own menu (New, Paste, View...), as in the list's own column (issue 1306: it was
        // swallowed and nothing opened until a left click had made the column current)
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            cx.stop_propagation();
            menu_view.update(cx, |v, cx| v.background_menu_in_column(menu_dir.clone(), window, cx));
        })
        // Files dropped on the column's empty space, or on one of its files, go into this column's folder, as in Finder. A folder
        // row takes its own drop first (`file_drop_target`). Without this the drop reached the list around all the columns, which
        // hands it to the current column's folder: for a file dragged from there, the folder it came from, so nothing happened
        // (issue 2670).
        .drag_over::<ExternalPaths>(move |s, paths, _, _| {
            if valid_item_drop(paths.paths(), &over_dir, true) { s.bg(drop_color).border_1().border_color(drop_border) } else { s }
        })
        .on_drag_move::<ExternalPaths>(drop_effect_over(hint_dir))
        .on_drop(move |paths: &ExternalPaths, _, cx| {
            if valid_item_drop(paths.paths(), &drop_dir, true) {
                crate::workspace::drop_files(paths, drop_dir.clone(), cx);
            }
        })
        // the same thin scrollbar as the other layouts (issue 560: "add scroll bar on the column view list")
        .relative()
        .child(body)
        .children(scroll.filter(|_| has_rows).map(|h| Scrollbar::vertical(&h).id(("col-bar", bar_key)).mode(scrollbar_mode())))
}

const GRID_GAP: Pixels = px(4.);
/// The List filled column by column: room above its rows and left of its first column.
const LIST_PAD_TOP: f32 = 8.;
const LIST_PAD_LEFT: f32 = 6.;
/// The List filled column by column: a column's narrowest and widest, what a cell adds to its name (the icon, the gaps and the
/// padding), and the most items whose names are measured for the columns' widths.
const LIST_COL_MIN: f32 = 140.;
const LIST_COL_MAX: f32 = 460.;
const LIST_CELL_CHROME: f32 = 8. + 20. + 8. + 8. + 12.;
const LIST_MEASURE_MOST: usize = 4000;
/// What a List cell adds to its name: with "Show checkboxes when selecting items" on, the checkbox (16) and its gap (8) stand ahead
/// of the icon, so a width measured without them cut every name by about three letters (issue 797).
fn list_chrome(cx: &App) -> f32 {
    LIST_CELL_CHROME + if cx.global::<crate::settings::Settings>().show_checkboxes { 16. + 8. } else { 0. }
}
/// How wide the column of an item being renamed stands: its own width, or the typed name with what a cell adds to
/// it, within the column limits every other column keeps (issue 4639).
fn rename_column_width(base: f32, typed: f32, chrome: f32) -> f32 {
    base.max((typed + chrome).clamp(LIST_COL_MIN, LIST_COL_MAX))
}
/// The List's item widths at the Size slider's stops (the second, 240, is the width it always had); the stop after the last is "as
/// wide as the longest name" (issue 797).
const LIST_WIDTHS: [f32; 4] = [180., 240., 320., 420.];
/// Grid sizes (Ctrl+= / Ctrl+-): tile width, row height, thumbnail pixels. A row is high enough for the picture and two whole lines
/// of the name (see `tile_name_room`).
pub(crate) const GRID_SIZES: [(f32, f32, u32); 8] = [(76., 102., 64), (92., 114., 80), (124., 150., 128), (172., 204., 192), (236., 276., 272), (412., 456., 512), (604., 648., 768), (796., 848., 1024)];
/// The height of one line of a tile's name. It is set on the label instead of left to the toolkit's default (1.618 of the text size,
/// 19.4 px): two such lines were higher than the room under the picture, and the second one was cut in half at the tile's edge
/// with "Compact items" on (a Discord report).
const TILE_NAME_LINE: f32 = 16.;

/// The height of a line of a tile's name for names drawn `text` px high. The names are as large as the list's (issue 841: they were
/// `text_xs`, a step smaller than every other text, whatever the text size was set to), and the line keeps the proportion
/// [`TILE_NAME_LINE`] has to 12 px text, so that two lines still fit under the picture.
fn tile_name_line(text: f32) -> f32 {
    (text * TILE_NAME_LINE / 12.).round().max(TILE_NAME_LINE)
}

/// A tile's row height: `base` was measured for names in lines of [`TILE_NAME_LINE`]; lines of `line` px make each of its two lines,
/// and each of the `extra` ones Settings adds, that much higher.
fn tile_row_h(base: f32, extra: usize, line: f32) -> f32 {
    base + 2. * (line - TILE_NAME_LINE) + extra as f32 * line
}

/// The lines a tile's name has beyond its two, from Settings (issue 452).
fn extra_name_lines() -> usize {
    crate::settings::tile_name_lines().clamp(2, 4) as usize - 2
}

/// Maximum rows the Grid Tiles rename box can auto-grow to (at least 3, or 2 + extra lines from Settings, issue 1700).
pub(crate) fn grid_rename_max_rows_for(extra_lines: usize) -> usize {
    (2 + extra_lines).max(3)
}

pub(crate) fn grid_rename_max_rows() -> usize {
    grid_rename_max_rows_for(extra_name_lines())
}

pub(crate) fn strip_rename_newlines(s: &str) -> String {
    s.replace(['\r', '\n'], "")
}

/// Strips any pasted or inserted line breaks from a multi-line rename box, keeping the cursor in place.
pub(crate) fn sanitize_textarea_newlines(state: &Entity<gpui_kit::component::input::TextareaState>, window: &mut Window, cx: &mut App) {
    let val = state.read(cx).value();
    if val.contains('\r') || val.contains('\n') {
        let clean = strip_rename_newlines(&val);
        let cursor = state.read(cx).cursor().min(clean.len());
        state.update(cx, |s, cx| {
            s.set_value(clean, window, cx);
            s.set_selected_range(cursor..cursor, cx);
        });
    }
}
/// The pixels a tile's picture is asked for: the size step's own, or what its box is on this screen when that is more. The box's
/// pixels exactly, not rounded up to some step: an icon made 176 px wide and drawn into 168 (medium tiles at 175 %) has every one
/// of its pixels spread over two of the screen's and is soft; made 168 px wide it is drawn pixel for pixel (issue 253, "this is
/// a valid issue in 1.0.0", which rounded up to 16).
fn picture_px(step: u32, visual: Pixels, scale: f32) -> u32 {
    step.max((f32::from(visual) * scale).ceil() as u32)
}

/// A card's lines: its name and each line of facts under it (type, size, date), at Fluent's line heights for their text sizes
/// (14 px text on 20, 12 px text on 16), with `CARD_LINE_GAP` between them. They are set on the lines instead of left to the
/// toolkit's default (1.618 of the text size): four default lines were 87 px in a card of 80, ran over its top and bottom, and
/// one card's date stood right on the next card's name (issue 366).
const CARD_NAME_LINE: f32 = 20.;
const CARD_FACT_LINE: f32 = 16.;
const CARD_LINE_GAP: f32 = 2.;
/// The height of a row of cards, with the gap between rows.
const CARD_ROW_H: f32 = 88.;

/// The room a card leaves above and below its text when it has all four lines (a file's): what keeps one card's text apart from
/// the next card's.
#[cfg(test)]
fn card_text_margin() -> f32 {
    (CARD_ROW_H - f32::from(GRID_GAP) - (CARD_NAME_LINE + 3. * CARD_FACT_LINE + 3. * CARD_LINE_GAP)) / 2.
}

/// How much of a tile the picture's side is, of the thumbnail's pixels.
const TILE_VISUAL: f32 = 0.75;

/// The room a tile has for its name, in px, at a grid size: the row without the gap between rows, the cell's outline and padding,
/// the picture with its frame and the gap under it. The same with "Compact items" on or off: what compact takes off the row
/// (`COMPACT_TILE_SAVE`) it takes off the frame, the gap and the padding.
#[cfg(test)]
fn tile_name_room(size: usize, compact: bool) -> f32 {
    let (_, row, thumb) = GRID_SIZES[size];
    let visual = thumb as f32 * TILE_VISUAL;
    let (row, padding, frame, gap) = if compact { (row - COMPACT_TILE_SAVE, 4., 0., 0.) } else { (row, 8., 4., 4.) };
    row - f32::from(GRID_GAP) - 2. - padding - (visual + frame) - gap
}
const DEFAULT_GRID_SIZE: u8 = 2;
/// Details row heights for the "Size" slider (30 = the classic one; 22 = as tight as File Explorer's compact rows, asked for on Threads).
pub(crate) const ROW_SIZES: [f32; 5] = [22., 30., 36., 44., 52.];
/// The same with "Compact items" on (Explorer's compact view: its rows are 22 px at the default size).
const COMPACT_ROW_SIZES: [f32; 5] = [20., 22., 28., 34., 42.];
/// The same with File Explorer's measures (`explorer_metrics`): its Details rows are 28 px apart at 100 % (Windows 11, classic look).
const EXPLORER_ROW_SIZES: [f32; 5] = [22., 28., 34., 42., 50.];
/// What "Compact items" takes off a tile's height: the picture's 4 px frame, the 4 px gap under it and 4 of the cell's 8 px padding.
const COMPACT_TILE_SAVE: f32 = 12.;
/// A line of the List layout, and the same with compact spacing (8 px less, as a Details row of the middle size).
const LIST_ROW: f32 = 32.;
const LIST_ROW_COMPACT: f32 = 26.;
const DEFAULT_ROW_SIZE: u8 = 1;

const SLOW_LOAD: std::time::Duration = std::time::Duration::from_millis(400);

/// Whether `path` is the drive root `root` ("D:\"), written with or without its backslash, in either case. Pure.
fn same_root(root: &Path, path: &Path) -> bool {
    let norm = |p: &Path| p.to_string_lossy().trim_end_matches('\\').to_ascii_uppercase();
    let r = norm(root);
    r.len() == 2 && r.ends_with(':') && r == norm(path)
}

fn empty_state(p: &Palette, icon: L, title: String, sub: &'static str) -> impl IntoElement {
    v_flex()
        .flex_1()
        .size_full()
        .items_center()
        .justify_center()
        .gap_2()
        .child(Icon::new(icon).size(px(40.)).text_color(p.text_tertiary))
        .child(div().text_color(p.text_secondary).child(title))
        .when(!sub.is_empty(), |d| d.child(div().text_xs().text_color(p.text_tertiary).child(sub)))
}

/// Inline rename: how far the edit box reaches left and right of the name (its border plus
/// padding), so the text inside starts exactly where the name was drawn and has the same width to
/// be read in. The two pixels beyond it on the right are the caret's: a box exactly as wide as the
/// name still scrolled it, to keep the caret in view (issue 1778).
const RENAME_INSET: f32 = 5.;
/// How far the rename field is lifted: the kit's text field draws its line 2 px lower than the row draws the same name, so the
/// name jumped down when F2 opened the box (issue 1146). Measured in Details (rows of 22 to 52 px), List and Columns.
const RENAME_TEXT_LIFT: f32 = 2.;
/// The same for the Grid's name box (smaller text, centred): measured 1 px (issue 1146, 1.1.4 still moved it down there).
const GRID_RENAME_LIFT: f32 = 1.;

/// The empty strip between the rows of the details list and the list's right edge (the preview pane, the other pane, the window).
///
/// WHY (issue 25, with a picture of a selection box squeezed into the last pixels of the Size column): a drag that starts on a row
/// moves the row, so a rubber band can start only where there is no row, and the rows reached the edge: 6 px of the list's own
/// padding were all the room there was. Explorer has such a strip by accident (its columns do not fill the width); here the name
/// column takes what is free, so the strip is made on purpose. The rows, their hover and selection fill and the column headings all
/// end before it; the scrollbar, when shown, lies over its outer part.
///
/// HOW WIDE (a fixed 24 px does not suit big monitors): 2 % of the list's width, never
/// under 20 px and never over 36 (3 % and 24 to 56 until 1.0.7: beside the preview pane the strip looked like a gap that
/// wasted the list's room, issue 786). A fixed strip is the same few millimetres on every screen, since these are the pixels Windows'
/// display scaling multiplies, but beside a list 1600 px wide it is a sliver, and that is where the name column has width to
/// spare. So a narrow list (a small window, two panes, the preview pane open) keeps the 24 px it can afford and a wide one gets
/// up to 56. Pure.
pub(crate) fn details_gutter(list_width: f32) -> f32 {
    (list_width * 0.02).clamp(20., 36.)
}

#[cfg(test)]
mod gutter_tests {
    use super::details_gutter;

    #[test]
    fn the_strip_grows_with_the_list_between_its_two_ends() {
        assert_eq!(details_gutter(0.), 20.);
        assert_eq!(details_gutter(740.), 20., "a 1300 px window with the sidebar and the preview pane");
        assert_eq!(details_gutter(1000.), 20.);
        assert_eq!(details_gutter(1200.), 24.);
        assert_eq!(details_gutter(1600.), 32., "the list of the picture in issue 25 (a 2560 px window)");
        assert_eq!(details_gutter(1800.), 36.);
        assert_eq!(details_gutter(4000.), 36.);
    }

    #[test]
    fn it_never_shrinks_while_the_list_widens() {
        let mut last = 0.;
        for w in (0..4000).step_by(10) {
            let g = details_gutter(w as f32);
            assert!(g >= last, "{w}");
            last = g;
        }
    }
}

/// Whether `path` names a `.lnk` shortcut (by its name only).
fn is_lnk(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
}

/// Whether `path` names a Windows library (`.library-ms`), by its name only.
fn is_library_file(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("library-ms"))
}

/// The folder a `.lnk` file points at, if it points at one (reads the link and asks the disk: call it off the UI thread).
pub(crate) fn shortcut_folder(link: &std::path::Path) -> Option<PathBuf> {
    rf_win::shortcut::resolve(link).ok().map(|i| i.target).filter(|t| !t.as_os_str().is_empty() && t.is_dir())
}

/// [`open_in_background`] for a file that may be a shortcut to a folder: that folder is handed to `folder` (to open it in rustyfiles,
/// as a folder would be), anything else goes to the shell as before. The link is read off the UI thread.
pub(crate) fn open_file_or_link(path: PathBuf, cx: &mut App, folder: impl FnOnce(PathBuf, &mut App) + 'static) {
    if !is_lnk(&path) {
        return open_in_background(path, cx);
    }
    cx.spawn(async move |cx| {
        let link = path.clone();
        let dir = cx.background_executor().spawn(async move { shortcut_folder(&link) }).await;
        let _ = cx.update(|cx| match dir {
            Some(dir) => folder(dir, cx),
            None => open_in_background(path, cx),
        });
    })
    .detach();
}

/// Where a file of a server (FTP, SFTP) is downloaded to be opened: a folder of its own for each folder of each server, so two files of
/// one name from two folders are two copies (#1716: both went to one folder by name, and the second, downloaded over the first, could
/// land in a program that still had the first open).
fn remote_open_dir(url: &std::path::Path) -> PathBuf {
    let folder = url.parent().map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
    // FNV-1a: the same folder gets the same name in every run, and the address (which can hold an FTP password) is not written out
    let hash = folder.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    std::env::temp_dir().join("rustyfiles-ftp").join(format!("{hash:016x}"))
}

pub(crate) fn open_in_background(path: PathBuf, cx: &mut App) {
    open_in_background_sorted(path, SortKey::Name, true, cx)
}

/// [`open_in_background`] for a file of a list sorted this way: an app that walks the file's folder (Photos) walks it in this order.
pub(crate) fn open_in_background_sorted(path: PathBuf, key: SortKey, ascending: bool, cx: &mut App) {
    // (the name test first: it costs nothing, and `exists` on a place that has to wake up holds the UI thread)
    if !rf_win::ftp::is_remote(&path) && crate::nav_touch::may_hold_archive(&path) && !path.exists() && crate::archive_view::split(&path).is_some() {
        // an item inside an archive: extract just it (Status Center), open the real file
        crate::archive_view::open_items(cx, vec![path]);
        return;
    }
    std::thread::spawn(move || {
        // FTP: download to a temp copy, then open that
        let own = !rf_win::ftp::is_remote(&path);
        let path = if !own {
            let name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            // (an SFTP server's name may be one Windows reads as a device, CON, or cuts short, `a.`: such a file is not opened)
            if rf_win::sftp::is_sftp(&path) && !rf_win::sftp::local_name_ok(&name.to_string_lossy()) {
                log::warn!("sftp open {path:?}: the name cannot be a file's name on Windows");
                return;
            }
            let dir = remote_open_dir(&path);
            let _ = std::fs::create_dir_all(&dir);
            let local = dir.join(name);
            if let Err(e) = rf_win::remote::download(&path.to_string_lossy(), &local) {
                log::warn!("ftp download {path:?}: {e}");
                return;
            }
            local
        } else {
            path
        };
        // (with the user's own program for the file's type when there is one: Settings > File types)
        match rf_win::openrules::open_in_order(&path, key, ascending) {
            // (the user's own file, not a copy fetched to be shown: it is one of the recent files now)
            Ok(_) if own && path.is_file() => rf_win::shell::note_recent(&path),
            Ok(_) => {}
            Err(e) => log::warn!("open {path:?}: {e}"),
        }
    });
}

impl Render for FolderView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.tc_on = cx.global::<crate::settings::Settings>().tc_keys;
        self.tc_unmark = cx.global::<crate::settings::Settings>().tc_arrows_unmark;
        // (the tiles' height follows the names' lines, which follow the text size: issue 841)
        self.name_line = tile_name_line(f32::from(crate::settings::list_text_px(window)));
        // an unfinished download's progress on its icon moves on: drawn again in a moment while one is shown
        if self.parts_shown.replace(false) && !self.part_tick {
            self.part_tick = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(700)).await;
                let _ = this.update(cx, |v, cx| {
                    v.part_tick = false;
                    cx.notify();
                });
            })
            .detach();
        }
        if std::mem::take(&mut self.pending_rename) {
            // Create the editor now, but focus it on the next frame: a focus target that is not
            // part of the frame being drawn gets dropped by GPUI.
            self.begin_rename(window, cx);
            cx.on_next_frame(window, |this, window, cx| {
                if let Some((_, inp)) = this.renaming.clone() {
                    inp.focus(window, cx);
                }
            });
        }
        let p = Palette::for_window(window);
        if self.view_mode == ViewMode::Details {
            self.refresh_auto_cols(window, cx);
        }
        let content = match self.location() {
            Location::Home => {
                let page = self.render_home(&p, window, cx);
                self.wrap_nav_anim(page, true)
            }
            Location::Settings => {
                let page = crate::settings_view::render(&p, window, cx, self.lens_owner, &self.settings_scroll);
                self.wrap_nav_anim(page, true)
            }
            Location::DiskUsage(root) => {
                let root = root.clone();
                let dv = match &self.disk_usage {
                    Some(dv) if dv.read(cx).root() == root => dv.clone(),
                    _ => {
                        let dv = cx.new(|cx| crate::disk_usage::DiskUsageView::new(root, cx));
                        cx.subscribe_in(&dv, window, |this, _, ev: &crate::disk_usage::DiskEvent, window, cx| match ev {
                            crate::disk_usage::DiskEvent::ShowInFolder(path) => {
                                if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
                                    this.set_reselect(name.to_string_lossy().into_owned());
                                    this.navigate(Location::Path(parent.to_path_buf()), cx);
                                }
                            }
                            // (this tab stays on the analysis: the workspace opens the folder in a tab of its own)
                            crate::disk_usage::DiskEvent::OpenInNewTab(path) => cx.emit(FolderEvent::OpenInNewTab(Location::Path(path.clone()))),
                            crate::disk_usage::DiskEvent::Delete(path) => this.delete_paths(vec![path.clone()], false, window, cx),
                        })
                        .detach();
                        self.disk_usage = Some(dv.clone());
                        dv
                    }
                };
                self.wrap_nav_anim(div().size_full().child(dv).into_any_element(), true)
            }
            Location::Downloads => {
                let dv = match &self.downloads {
                    Some(dv) => dv.clone(),
                    None => {
                        let dv = cx.new(|cx| crate::downloads_view::DownloadsView::new(false, cx));
                        self.downloads = Some(dv.clone());
                        dv
                    }
                };
                self.wrap_nav_anim(div().size_full().child(dv).into_any_element(), true)
            }
            Location::WhatsNew => {
                // (no slide of the tab's content on top: the page enters by itself, a stagger of its parts)
                crate::whats_new::render(&p, cx, &self.settings_scroll)
            }
            Location::RecycleBin => {
                let rv = self.bin_view(cx);
                self.wrap_nav_anim(div().size_full().child(rv).into_any_element(), true)
            }
            _ => self.render_details(&p, window, cx),
        };
        div()
            .id("folder-view")
            .key_context(FOLDER_CTX)
            .track_focus(&self.focus)
            .size_full()
            .on_action(cx.listener(|this, _: &BackspaceBack, window, cx| {
                if this.focus.is_focused(window) && this.renaming.is_none()
                    && (!cx.global::<crate::settings::Settings>().backspace_to_parent || !parent_backspace_list(this.location()))
                    && crate::keymap_editor::capturing(cx).is_none()
                {
                    this.back(cx);
                } else {
                    // Parent mode is handled before shortcut dispatch in the workspace.
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &SelectNext, _, cx| {
                if this.bin_key_move(1, false, cx) {
                } else if !this.home_arrow(HomeMove::Down, cx) {
                    // (from the ".." row the keyboard comes down onto the first item: with no cursor a move down goes there)
                    this.parent_focus = false;
                    this.key_move(this.row_step(), cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SelectPrev, _, cx| {
                if this.bin_key_move(-1, false, cx) {
                } else if !this.home_arrow(HomeMove::Up, cx) {
                    // Settings → "parent_row": Up from the first row goes onto the ".." row, as in Total Commander, and Up there
                    // stays there (with no cursor a move up would go to the last item)
                    if this.parent_row_focused(cx) {
                        return;
                    }
                    if this.renaming.is_none() && this.has_parent_row(cx) && this.cursor.is_some_and(|c| (c as isize) < this.row_step().max(1)) {
                        this.focus_parent_row(cx);
                        return;
                    }
                    this.key_move(-this.row_step(), cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ExtendNext, _, cx| if !this.bin_key_move(1, true, cx) { this.move_cursor(this.row_step(), true, cx) }))
            .on_action(cx.listener(|this, _: &ExtendPrev, _, cx| if !this.bin_key_move(-1, true, cx) { this.move_cursor(-this.row_step(), true, cx) }))
            .on_action(cx.listener(|this, _: &SelectLeft, _, cx| {
                // the Recycle Bin's own list takes the arrow first
                if this.bin_key_move(-1, false, cx) {
                    return;
                }
                match this.view_mode {
                _ if this.renaming.is_some() => {}
                _ if matches!(this.location(), Location::Home) => {
                    this.home_arrow(HomeMove::Left, cx);
                }
                ViewMode::Grid => this.key_move(-this.side_step(), cx),
                ViewMode::Columns => this.up(cx),
                ViewMode::Details => {}
            }
            }))
            .on_action(cx.listener(|this, _: &SelectRight, _, cx| {
                // the Recycle Bin's own list takes the arrow first
                if this.bin_key_move(1, false, cx) {
                    return;
                }
                match this.view_mode {
                _ if this.renaming.is_some() => {}
                _ if matches!(this.location(), Location::Home) => {
                    this.home_arrow(HomeMove::Right, cx);
                }
                ViewMode::Grid => this.key_move(this.side_step(), cx),
                ViewMode::Columns => {
                    if let Some(ei) = this.cursor_entry().filter(|&ei| this.entries[ei as usize].is_dir()) {
                        this.open_entry(ei, cx);
                    }
                }
                ViewMode::Details => {}
            }
            }))
            .on_action(cx.listener(|this, _: &ExtendLeft, _, cx| {
                if this.bin_key_move(-1, true, cx) {
                } else if this.renaming.is_none() && this.view_mode == ViewMode::Grid {
                    this.move_cursor(-this.side_step(), true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExtendRight, _, cx| {
                if this.bin_key_move(1, true, cx) {
                } else if this.renaming.is_none() && this.view_mode == ViewMode::Grid {
                    this.move_cursor(this.side_step(), true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PageDown, _, cx| {
                if this.bin_key_move(PAGE_STEP, false, cx) {
                } else if !this.home_arrow(HomeMove::PageDown, cx) {
                    this.key_move(PAGE_STEP, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &PageUp, _, cx| {
                if this.bin_key_move(-PAGE_STEP, false, cx) {
                } else if !this.home_arrow(HomeMove::PageUp, cx) {
                    this.key_move(-PAGE_STEP, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ExtendPageDown, _, cx| if !this.bin_key_move(PAGE_STEP, true, cx) { this.move_cursor(PAGE_STEP, true, cx) }))
            .on_action(cx.listener(|this, _: &ExtendPageUp, _, cx| if !this.bin_key_move(-PAGE_STEP, true, cx) { this.move_cursor(-PAGE_STEP, true, cx) }))
            .on_action(cx.listener(|this, _: &SelectFirst, _, cx| {
                if this.bin_key_move(isize::MIN / 2, false, cx) {
                } else if !this.home_arrow(HomeMove::First, cx) {
                    this.key_move(isize::MIN / 2, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &SelectLast, _, cx| {
                if this.bin_key_move(isize::MAX / 2, false, cx) {
                } else if !this.home_arrow(HomeMove::Last, cx) {
                    this.key_move(isize::MAX / 2, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &ExtendFirst, _, cx| if !this.bin_key_move(isize::MIN / 2, true, cx) { this.move_cursor(isize::MIN / 2, true, cx) }))
            .on_action(cx.listener(|this, _: &ExtendLast, _, cx| if !this.bin_key_move(isize::MAX / 2, true, cx) { this.move_cursor(isize::MAX / 2, true, cx) }))
            .on_action(cx.listener(|this, _: &SelectAll, _, cx| {
                if matches!(this.location(), Location::RecycleBin) {
                    if let Some(rv) = this.recycle.clone() {
                        rv.update(cx, |r, cx| r.select_all(cx));
                    }
                    return;
                }
                this.selected = this.visible.iter().copied().collect();
                this.focus_walk = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleAllGroups, _, cx| this.toggle_all_groups(cx)))
            .on_action(cx.listener(|this, _: &InvertSelection, _, cx| {
                if matches!(this.location(), Location::RecycleBin) {
                    if let Some(rv) = this.recycle.clone() {
                        rv.update(cx, |r, cx| r.invert_selection(cx));
                    }
                    return;
                }
                let next: HashSet<u32> = this.visible.iter().copied().filter(|i| !this.selected.contains(i)).collect();
                this.selected = next;
                this.focus_walk = false;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ToggleSelection, _, cx| {
                if let Some(ei) = this.cursor.and_then(|c| this.visible.get(c)).copied() {
                    if !this.selected.remove(&ei) {
                        this.selected.insert(ei);
                    }
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &ClearSelection, window, cx| {
                // an open convert ring takes Esc for itself: it goes away and the selection stays (it is what the ring was opened for)
                if this.ring.escape() {
                    cx.notify();
                    return;
                }
                if QUICK_LOOK_OPEN.load(Ordering::Relaxed) {
                    cx.emit(FolderEvent::CloseDirectLook);
                    return;
                }
                if this.renaming.is_some() {
                    this.cancel_rename(window, cx);
                    return;
                }
                // Esc cancels a pending cut before it clears the selection (issue 1927): the items stop waiting to be
                // moved, and the selection stays for whatever comes next; a second Esc clears it
                if crate::cut_marks::cancel() {
                    cx.notify();
                    return;
                }
                this.selected.clear();
                this.focus_walk = false;
                cx.emit(FolderEvent::Escape);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenSelected, window, cx| {
                if this.renaming.is_some() {
                    this.commit_rename(window, cx)
                } else if this.parent_row_focused(cx) {
                    // Enter on the ".." row is Up
                    this.up(cx)
                } else {
                    this.open_selected(cx)
                }
            }))
            .on_action(cx.listener(|this, _: &OpenInDirectLook, _, cx| {
                if !this.open_in_directlook(cx) {
                    cx.propagate();
                }
            }))
            .on_action(cx.listener(|this, _: &OpenInNewWindow, _, cx| {
                // the selected folders (a handful at most), or this folder with none selected
                let dirs: Vec<PathBuf> = this.selection_with_kind().into_iter().filter(|(_, d)| *d).map(|(p, _)| p).take(8).collect();
                if dirs.is_empty() && this.selected.is_empty() {
                    cx.emit(FolderEvent::OpenInNewWindow(this.location().clone()));
                }
                for d in dirs {
                    cx.emit(FolderEvent::OpenInNewWindow(Location::Path(d)));
                }
            }))
            .on_action(cx.listener(|this, _: &Properties, _, cx| {
                // Home: the tile a click selected (a drive, a pinned folder, a recent item) is what Alt+Enter is about, whatever
                // Settings says about the recent items' menu (issue 1456: Alt+Enter on a selected drive did nothing)
                if let Some(p) = this.home_selected.clone().filter(|_| matches!(this.location(), Location::Home) && this.selection_paths().is_empty()) {
                    crate::properties_view::open(vec![p], this.images.clone(), cx);
                    return;
                }
                this.properties(cx)
            }))
            .on_action(cx.listener(|this, _: &OpenWith, _, cx| this.open_with(cx)))
            .on_action(cx.listener(|this, _: &CopyItems, window, cx| this.copy_to_clipboard(rf_win::fileops::Transfer::Copy, window, cx)))
            .on_action(cx.listener(|this, _: &CutItems, window, cx| this.copy_to_clipboard(rf_win::fileops::Transfer::Move, window, cx)))
            .on_action(cx.listener(|this, _: &PasteItems, window, cx| this.paste(window, cx)))
            .on_action(cx.listener(|this, _: &PasteIntoSelected, window, cx| this.paste_into_selected(window, cx)))
            .on_action(cx.listener(|this, _: &PasteShortcut, window, cx| this.paste_shortcuts(window, cx)))
            .on_action(cx.listener(|this, _: &DuplicateItems, _, cx| {
                // (in the rename box the chord is AltGr+D on some keyboards, a letter: the box has it)
                if this.renaming.is_some() {
                    cx.propagate();
                } else {
                    this.duplicate_selected(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &CopyToOtherPane, _, cx| this.to_other_pane(rf_win::fileops::Transfer::Copy, cx)))
            .on_action(cx.listener(|this, _: &MoveToOtherPane, _, cx| this.to_other_pane(rf_win::fileops::Transfer::Move, cx)))
            .on_action(cx.listener(|this, _: &DeleteItems, w, cx| {
                if !this.bin_delete(w, cx) {
                    this.delete_selected(false, w, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &DeletePermanently, w, cx| {
                if !this.bin_delete(w, cx) {
                    this.delete_selected(true, w, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &RenameItem, window, cx| {
                if this.selected.len() > 1 {
                    // in place, when the setting says so and it can be (issue 435); the bulk rename window otherwise
                    let in_place = cx.global::<crate::settings::Settings>().rename_several_in_place;
                    if !(in_place && this.renaming.is_none() && this.begin_multi_rename(window, cx)) {
                        cx.emit(FolderEvent::BulkRename(this.selection_paths()));
                    }
                } else {
                    this.begin_rename(window, cx)
                }
            }))
            .on_action(cx.listener(|this, _: &NewFolder, window, cx| this.create_new(true, window, cx)))
            .on_action(cx.listener(|this, _: &NewTextFile, window, cx| this.create_new(false, window, cx)))
            .on_action(cx.listener(|this, _: &DownloadFromLink, window, cx| this.download_from_link(window, cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| this.copy_path(cx)))
            .on_action(cx.listener(|this, _: &CopyPathQuoted, _, cx| this.copy_path_with(true, cx)))
            .on_action(cx.listener(|this, _: &CopyName, _, cx| this.copy_names(false, cx)))
            .on_action(cx.listener(|this, _: &CopyNameWithoutExtension, _, cx| this.copy_names(true, cx)))
            .on_action(cx.listener(|this, _: &RotateRight, window, cx| this.rotate_selection(true, window, cx)))
            .on_action(cx.listener(|this, _: &RotateLeft, window, cx| this.rotate_selection(false, window, cx)))
            .on_action(cx.listener(|this, _: &Redo, _, cx| {
                if this.renaming.is_none() {
                    crate::undo::redo(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom(1, cx)))
            .on_action(cx.listener(|this, _: &AddToShelf, _, cx| {
                let paths = this.selection_paths();
                if !paths.is_empty() {
                    cx.emit(FolderEvent::AddToShelf(paths));
                }
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom(-1, cx)))
            .on_action(cx.listener(|this, _: &Undo, _, cx| {
                if this.renaming.is_none() {
                    crate::undo::undo(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ShowContextMenu, window, cx| {
                let bg = this.selected.is_empty();
                this.show_context_menu(bg, window, cx)
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                // a key ends a wheel click's auto-scroll (and still does its own job)
                this.end_autoscroll(cx);
                this.on_typeahead(ev, cx)
            }))
            .on_key_up(cx.listener(|this, ev: &KeyUpEvent, _, cx| this.on_key_up(ev, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, ev: &MouseDownEvent, window, cx| this.begin_autoscroll(ev.position, window, cx)))
            // The window hears these too (issue 3588). The press stops here so one press steps once and a split pane
            // keeps stepping its own history.
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.back(cx);
                    cx.stop_propagation();
                }),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.forward(cx);
                    cx.stop_propagation();
                }),
            )
            .relative()
            .child(content)
            .when_some(self.autoscroll.as_ref().map(|a| a.anchor), |d, anchor| d.child(autoscroll_layer(anchor, &p, cx)))
    }
}

/// A wheel click's auto-scroll (see [`FolderView::begin_autoscroll`]).
struct AutoScroll {
    /// Where the wheel was clicked, in the window.
    anchor: Point<Pixels>,
    handle: ScrollHandle,
    began: Instant,
    /// The frame the last step was taken off, for the length of this one.
    last: Instant,
}

/// How fast a drag scrolls the list, in pixels a frame: 0 away from the edges, faster the nearer the pointer is to the top
/// (negative: up) or the bottom edge (positive). `y` is the pointer's distance from the list's top, `height` the list's height. Pure.
pub(crate) fn drag_edge_speed(y: f32, height: f32) -> f32 {
    // the band at each edge that scrolls, smaller on a short list so that its middle still takes a drop
    let band = (height / 5.).clamp(12., 48.);
    const FASTEST: f32 = 18.;
    if y < band {
        -FASTEST * (1. - y.max(0.) / band).max(0.15)
    } else if y > height - band {
        FASTEST * (1. - (height - y).max(0.) / band).max(0.15)
    } else {
        0.
    }
}

/// How fast the list runs for the pointer `dy` pixels below the spot of the wheel click, in pixels a second (above the spot:
/// negative). The curve is Chrome's, so that a wheel click moves the list the way it moves a page in a browser: still within a
/// circle around the spot, then faster the farther the pointer goes, with no ceiling of its own - the far edge of a tall window
/// flies. At half Chrome's speed, which on a grid of pictures flew past the one the pointer asked for (2026-12-08: "too fast").
/// Pure.
pub(crate) fn autoscroll_speed(dy: f32) -> f32 {
    // Chrome's own figures (third_party/blink/renderer/core/page/autoscroll_controller.cc): kNoMiddleClickAutoscrollRadius 15,
    // kExponent 2.2, and a velocity of 0.000008 a millisecond, which its fling scrolls 5000 times a second - 0.04 pixels a second
    // for a pixel raised to 2.2. This is that, halved.
    const STILL: f32 = 15.;
    const EXPONENT: f32 = 2.2;
    const PER_PIXEL: f32 = 0.02;
    let d = dy.abs();
    if d <= STILL { 0. } else { dy.signum() * d.powf(EXPONENT) * PER_PIXEL }
}

/// How far the list moves in a frame that took `dt`: [`autoscroll_speed`] is pixels a second, so a screen at another refresh rate,
/// or a frame that came late, keeps the same speed on screen instead of moving further each step. `dt` is bounded because a frame
/// that took long (a gallery still reading its pictures) is one step of that speed, not a jump across the list.
pub(crate) fn autoscroll_frame_step(dy: f32, dt: Duration) -> f32 {
    autoscroll_speed(dy) * dt.as_secs_f32().clamp(0.001, 0.05)
}

/// Whether the place the tab is on keeps its Downloads page: it is made when the page is first
/// shown and let go when the tab leaves it, so a tab that once showed Downloads does not ask the
/// add-on every 600 ms for the rest of its life. Pure.
fn downloads_kept(at: &Location) -> bool {
    matches!(at, Location::Downloads)
}

/// Over the view while the auto-scroll runs: the mark at the spot of the wheel click, and a layer that takes the next press (any
/// button) to end it, so that press does nothing else. A wheel held and moved ends it on its release.
fn autoscroll_layer(anchor: Point<Pixels>, p: &Palette, cx: &mut Context<FolderView>) -> AnyElement {
    let mark = deferred(
        anchored().position(point(anchor.x - px(14.), anchor.y - px(14.))).child(
            div()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.card_bg)
                .border_1()
                .border_color(p.border)
                .shadow_md()
                .child(Icon::new(L::ChevronsUpDown).size(px(16.)).text_color(p.text_secondary)),
        ),
    );
    div()
        .id("autoscroll-layer")
        .absolute()
        .inset_0()
        .occlude()
        .cursor(CursorStyle::ResizeUpDown)
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.end_autoscroll(cx)
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.end_autoscroll(cx)
        }))
        .on_mouse_down(MouseButton::Middle, cx.listener(|this, _: &MouseDownEvent, _, cx| {
            cx.stop_propagation();
            this.end_autoscroll(cx)
        }))
        // held and moved (not a quick click): the scroll ends with the release, as in Windows' lists
        .on_mouse_up(MouseButton::Middle, cx.listener(|this, ev: &MouseUpEvent, _, cx| {
            if let Some(a) = &this.autoscroll {
                let moved = (ev.position.y - a.anchor.y).abs() > px(24.) || (ev.position.x - a.anchor.x).abs() > px(24.);
                if moved && a.began.elapsed() > Duration::from_millis(350) {
                    this.end_autoscroll(cx);
                }
            }
        }))
        .child(mark)
        .into_any_element()
}

/// `RUSTYFILES_TRACE_LIVE=1`: log listing and live-update timings (benchmarks).
fn trace_live() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RUSTYFILES_TRACE_LIVE").is_some())
}

/// What the first click of a possible double click was made on: the listing it was made in (`FolderView::load_serial`) and the
/// entry's name, `None` for the empty area.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FirstClick {
    load: u64,
    name: Option<Arc<str>>,
}

/// A click on an item in a column beside the list's own: the item, and when.
struct ColPick {
    target: PathBuf,
    is_dir: bool,
    at: Instant,
}

struct RowPress {
    origin: Point<Pixels>,
    /// The entry the press was on: a drag hands the selection over starting from it.
    item: u32,
    open_on_release: bool,
    on_release: Release,
    /// Pressed beside the item's icon and name (Details and Columns, whose rows are as wide as the list): moved, the press draws a
    /// selection box instead of dragging the item, as in Explorer (issue 239: a list of long rows had nowhere to start a box from).
    /// With Ctrl or Shift the box adds to the selection.
    band: Option<bool>,
}

/// What the release of a press on an item does when the press did not become a drag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Release {
    Nothing,
    /// Ctrl and a press on a selected item: it leaves the selection.
    Deselect(u32),
    /// A plain press inside a selection of several: only the pressed item stays selected.
    SelectOnly,
}

/// Whether a click that Windows counts as the second of a double click is one HERE: its first click was made in this same listing
/// and on the same thing (the entry `name`, or the empty area for `None`).
///
/// WHY (a user on Discord, 2026-11-14: "when you click on one of the drive really fast like usual explorer thing the folders doesn't
/// load"). A drive or a folder tile of the Home page, a place in the sidebar, a part of the address opens on ONE click. A user who
/// double-clicks it, as in Explorer, sent a second click, and that click landed on whatever the new listing had under the pointer by
/// then: Windows still called it a double click, so the folder there was opened too (a double click on drive C: ended inside
/// `C:\MSI`), or, on the empty area with "double-click an empty area to go up" on, the drive was left again. Windows counts clicks by
/// time and place alone; what was under them is ours to know.
/// The list's and the Settings page's scrollbars: shown while scrolling, or all the time when Windows is set to always show
/// scrollbars (Windows 10's "Automatically hide scroll bars" off) or Settings says so.
pub(crate) fn scrollbar_mode() -> ScrollbarMode {
    let always = crate::settings::SCROLLBAR_ALWAYS.load(std::sync::atomic::Ordering::Relaxed) || rf_win::scrollbars::always_shown();
    if always { ScrollbarMode::Always } else { ScrollbarMode::Scrolling }
}

/// The grid's name of a right-to-left name in as many lines as the grid gives a name (issue 115): GPUI wraps such a run after every
/// letter, so the name is split here, at its spaces, by measured width; each line is then drawn unwrapped (the last one ends in "…"
/// when it is still too long). One line when it fits or has no space to split at. A last line that is still too long is cut here
/// too, with the "…" at the END of its text: drawn right to left, that is its LEFT side, where a right-to-left reader expects it
/// (issue 115: the text renderer's own cut put it on the right).
fn rtl_grid_lines(name: &str, avail: Pixels, window: &Window) -> Vec<String> {
    let style = window.text_style();
    let size = crate::settings::list_text_px(window);
    let width = |s: &str| {
        let text: SharedString = s.to_string().into();
        let run = style.to_run(text.len());
        window.text_system().shape_line(text, size, &[run], None).width
    };
    rtl_lines(name, avail, 2 + extra_name_lines(), &width)
}

/// [`rtl_grid_lines`] with the measuring handed in: at most `max` lines, each as many whole words as fit.
///
/// WHY `max` (issue 3315). The split was written for the two lines a tile had; with "Name lines in the grid" set to 3 or 4 an Arabic
/// name still stopped after two, while a Latin one beside it used all four.
fn rtl_lines(name: &str, avail: Pixels, max: usize, width: &dyn Fn(&str) -> Pixels) -> Vec<String> {
    if width(name) <= avail {
        return vec![name.to_string()];
    }
    let words: Vec<&str> = name.split(' ').collect();
    let mut rest = &words[..];
    let mut lines = Vec::new();
    while lines.len() + 1 < max.max(1) && width(&rest.join(" ")) > avail {
        let mut take = 0;
        for i in 1..rest.len() {
            if width(&rest[..i].join(" ")) > avail {
                break;
            }
            take = i;
        }
        // (a first word wider than the tile: it and what follows are the last line, cut)
        if take == 0 {
            break;
        }
        lines.push(rest[..take].join(" "));
        rest = &rest[take..];
    }
    lines.push(cut_to_width(&rest.join(" "), avail, width));
    lines
}

/// `text` as it is when it fits in `avail`, else shortened at its end (in reading order) to what fits with "…" after it.
fn cut_to_width(text: &str, avail: Pixels, width: &dyn Fn(&str) -> Pixels) -> String {
    if width(text) <= avail {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        // (a right-to-left mark after the "…": the text renderer lays the line out left to right, and a "…" with nothing strong
        // after it took that direction and stood on the right; between two right-to-left letters it goes with them, to the left)
        let cut: String = chars.iter().collect::<String>().trim_end().to_string() + "…\u{200F}";
        if width(&cut) <= avail {
            return cut;
        }
    }
    "…".to_string()
}

/// The shared layout's (row, grid) sizes after the default sizes of Settings went from `before` to `now`: the one that changed is
/// taken, the other stays as the shared layout has it. Pure.
fn shared_sizes_after(shared: (u8, u8), before: (u8, u8), now: (u8, u8)) -> (u8, u8) {
    (if before.0 != now.0 { now.0 } else { shared.0 }, if before.1 != now.1 { now.1 } else { shared.1 })
}

#[cfg(test)]
mod shared_size_tests {
    use super::shared_sizes_after;

    #[test]
    fn the_default_size_that_changed_becomes_the_shared_layouts_and_the_other_stays() {
        // (issue 878, with the same layout in all folders) the row default goes from 1 to 4: the shared grid size, chosen in a tab, stays
        assert_eq!(shared_sizes_after((1, 3), (1, 2), (4, 2)), (4, 3));
        assert_eq!(shared_sizes_after((2, 3), (1, 2), (1, 0)), (2, 0));
        assert_eq!(shared_sizes_after((2, 3), (1, 2), (4, 0)), (4, 0));
        assert_eq!(shared_sizes_after((2, 3), (1, 2), (1, 2)), (2, 3));
    }
}

/// The key in the layouts file under which "the same layout in all folders" keeps its one layout (`<` cannot start a real path).
const SHARED_LAYOUT: &str = "<all folders>";
/// The layouts' key of the one layout all searches share.
const SEARCH_LAYOUT: &str = "<search results>";
/// The layouts' key of a tag's layout.
fn tag_layout_key(id: u32) -> PathBuf {
    PathBuf::from(format!("<tag {id}>"))
}

/// How long the pointer rests on an item before "Select on hover" selects it: the system's hover time (Control Panel › Mouse;
/// 400 ms out of the box), as Explorer's "point to select" waits.
#[cfg(windows)]
fn hover_time() -> std::time::Duration {
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETMOUSEHOVERTIME, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut ms: u32 = 0;
    let ok = unsafe { SystemParametersInfoW(SPI_GETMOUSEHOVERTIME, 0, Some(&mut ms as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)) }.is_ok();
    std::time::Duration::from_millis(if ok && ms > 0 { ms.min(5000) as u64 } else { 400 })
}

#[cfg(not(windows))]
fn hover_time() -> std::time::Duration {
    std::time::Duration::from_millis(400)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HoverSelect {
    None,
    SelectOnly,
    Add,
    Range,
}

/// What a settled hover over an item does under Settings → "Select on hover" (issue 603).
/// Hovering an already-selected item without modifiers leaves the selection alone so a multi-selection
/// can be right-clicked or dragged without collapsing to the hovered item.
fn hover_select_action(already_selected: bool, busy: bool, ctrl: bool, shift: bool) -> HoverSelect {
    if busy {
        return HoverSelect::None;
    }
    if shift {
        HoverSelect::Range
    } else if ctrl {
        if already_selected { HoverSelect::None } else { HoverSelect::Add }
    } else if already_selected {
        HoverSelect::None
    } else {
        HoverSelect::SelectOnly
    }
}

#[cfg(test)]
mod hover_media_tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    /// Issue 3413: details read for a file are not shown for another file written under its name.
    #[test]
    fn details_of_a_replaced_file_are_not_kept() {
        let mut map = super::HoverMediaMap::new();
        let path = PathBuf::from(r"C:\x\icon.png");
        map.insert(path.clone(), ((1000, 300), Arc::new(vec![("Boyutlar", "16 x 16".to_string())])));
        assert_eq!(super::hover_media_kept(&map, &path, (1000, 300)).unwrap()[0].1, "16 x 16");
        assert!(super::hover_media_kept(&map, &path, (2000, 300)).is_none(), "written again: another date");
        assert!(super::hover_media_kept(&map, &path, (1000, 9000)).is_none(), "the same date and another size");
        assert!(super::hover_media_kept(&map, Path::new(r"C:\x\other.png"), (1000, 300)).is_none());
    }
}

#[cfg(test)]
mod hover_select_tests {
    use super::{HoverSelect, hover_select_action};

    #[test]
    fn hovering_an_already_selected_item_preserves_selection() {
        assert_eq!(hover_select_action(true, false, false, false), HoverSelect::None);
        assert_eq!(hover_select_action(true, false, true, false), HoverSelect::None);
    }

    #[test]
    fn hovering_an_unselected_item_selects_or_extends_according_to_modifiers() {
        assert_eq!(hover_select_action(false, false, false, false), HoverSelect::SelectOnly);
        assert_eq!(hover_select_action(false, false, true, false), HoverSelect::Add);
        assert_eq!(hover_select_action(false, false, false, true), HoverSelect::Range);
        // Shift+hover over an already-selected item still adjusts the range from the anchor.
        assert_eq!(hover_select_action(true, false, false, true), HoverSelect::Range);
    }

    #[test]
    fn busy_states_suppress_hover_selection() {
        assert_eq!(hover_select_action(false, true, false, false), HoverSelect::None);
        assert_eq!(hover_select_action(false, true, true, false), HoverSelect::None);
        assert_eq!(hover_select_action(false, true, false, true), HoverSelect::None);
    }
}

/// Whether a press is the second of a pair of quick clicks (2nd, 4th, 6th...): Windows' own pairing, where a third quick click is
/// the first of the next pair.
/// What a press on a row becomes when the pointer moves with the button down: `Some` is a selection box (`Some(true)`: one that adds
/// to the selection, the press was made with Ctrl or Shift), `None` a drag of the item.
///
/// In the Details and Columns views a row is as wide as the list, so the list has no empty area to start a box from: there a press
/// on the row's empty space starts one, as in Explorer (issue 239), and a press on the item itself, its icon, its name or the text
/// of any other cell, drags it. `on_item` is that press. WHY the other cells count (a Discord report, 2026-11-24, on 0.9.9): only
/// the name and the icon did, so a file taken by its date or size "cannot be dragged out, it only gets highlighted", and a short
/// name left almost nothing to take it by. `boxes_from_rows` is the setting that turns the whole rule off: every press on a row
/// then drags, as before 0.9.9, and a box starts from the empty area below the rows.
/// Whether a press on a row starts a selection box (`Some(adds)`) rather than taking the item (`None`). A row that was already
/// selected is taken from anywhere, as in Explorer: the selection is what one came to drag, and a press on its row's empty space
/// that drew a box instead felt random (issue 393); with Ctrl it is a copy, as Explorer's. Elsewhere a row's empty space starts a
/// box, unless the setting says rows never do; with Ctrl or Shift the box adds to the selection.
fn row_press_band(mode: ViewMode, on_item: bool, was_selected: bool, boxes_from_rows: bool, plain: bool) -> Option<bool> {
    let takes_item = on_item || was_selected;
    (boxes_from_rows && matches!(mode, ViewMode::Details | ViewMode::Columns) && !takes_item).then_some(!plain)
}

/// Whether a right-click on a Details row opens the item's menu (`true`) or falls through to the folder's background menu (`false`).
fn details_right_click_hits_item(names_only: bool, renaming_row: bool, hits_name: bool) -> bool {
    !names_only || renaming_row || hits_name
}

#[cfg(test)]
mod row_press_tests {
    #[test]
    fn details_blank_right_click_follows_names_only() {
        use super::details_right_click_hits_item;
        for renaming in [false, true] {
            for hits_name in [false, true] {
                assert!(
                    details_right_click_hits_item(false, renaming, hits_name),
                    "with full-row selection the whole row opens the item menu",
                );
            }
        }
        assert!(!details_right_click_hits_item(true, false, false));
        assert!(details_right_click_hits_item(true, false, true));
        assert!(details_right_click_hits_item(true, true, false));
        assert!(details_right_click_hits_item(true, true, true));
    }

    #[test]
    fn details_box_must_reach_the_icon_or_the_visible_label() {
        use super::{Bounds, NameTargets, point, px};
        let rect = |x, y, r, b| Bounds::from_corners(point(px(x), px(y)), point(px(r), px(b)));
        let targets = NameTargets { icon: Some(rect(18., 7., 34., 23.)), label: Some(rect(42., 5., 93., 25.)) };
        assert!(targets.touches(rect(20., 10., 20., 10.)));
        assert!(targets.touches(rect(92., 0., 120., 90.)));
        assert!(!targets.touches(rect(35., 0., 41., 90.)));
        assert!(!targets.touches(rect(94., 0., 400., 90.)));
        assert!(!targets.touches(rect(0., 0., 400., 4.)));
    }

    use super::{ViewMode, row_press_band};

    #[test]
    fn a_row_is_dragged_by_its_item_and_starts_a_box_from_its_empty_space() {
        for mode in [ViewMode::Details, ViewMode::Columns] {
            assert_eq!(row_press_band(mode, true, false, true, true), None, "a press on the name, the icon or a cell's text drags the item");
            assert_eq!(row_press_band(mode, false, false, true, true), Some(false), "a press on an unselected row's empty space starts a box");
            assert_eq!(row_press_band(mode, false, false, true, false), Some(true), "with Ctrl or Shift the box adds to the selection");
            assert_eq!(row_press_band(mode, false, false, false, true), None, "with the setting off the whole row drags");
            assert_eq!(row_press_band(mode, false, false, false, false), None);
            // issue 393: a selected row is dragged from anywhere on it, as in Explorer
            assert_eq!(row_press_band(mode, false, true, true, true), None, "a selected row's empty space drags the selection");
            assert_eq!(row_press_band(mode, false, true, true, false), None, "with Ctrl too: a Ctrl drag of the selection copies it");
        }
        // (a tile has empty space around it: a press on the tile always takes the item)
        assert_eq!(row_press_band(ViewMode::Grid, false, false, true, true), None);
    }
}

#[cfg(test)]
mod rename_column_tests {
    use super::{LIST_COL_MAX, LIST_COL_MIN, rename_column_width};

    /// Issue 4639: renaming a short name in the List kept the narrow column, so the longer new name was cut off.
    #[test]
    fn the_rename_column_grows_with_the_typed_name() {
        let chrome = 56.;
        // a short name in the narrowest column: typing past it widens the column to the typed name
        assert_eq!(rename_column_width(LIST_COL_MIN, 200., chrome), 256.);
        // a typed name that still fits leaves the column as its names made it
        assert_eq!(rename_column_width(300., 100., chrome), 300.);
        // and the widest a column stands is still the limit, however long the typed name gets
        assert_eq!(rename_column_width(LIST_COL_MIN, 900., chrome), LIST_COL_MAX);
    }
}

#[cfg(test)]
mod filter_enter_tests {
    use super::{FilterEnter, filter_enter_target, hand_cursor, home_tile_opens_on_single_click};
    use crate::settings::ClickPref;
    use std::collections::HashSet;

    #[test]
    fn enter_without_arrows_selects_first_result_not_old_selection() {
        let visible = [12, 4, 9];
        for selected in [HashSet::new(), HashSet::from([4]), HashSet::from([99])] {
            assert_eq!(filter_enter_target(&visible, &selected, false, |_| false), Some(FilterEnter::SelectFirst));
        }
    }

    #[test]
    fn enter_after_arrows_opens_the_single_visible_selection() {
        let visible = [12, 4, 9];
        assert_eq!(filter_enter_target(&visible, &HashSet::from([4]), true, |_| false), Some(FilterEnter::OpenSelected(4)));
        assert_eq!(filter_enter_target(&visible, &HashSet::from([12]), true, |_| false), Some(FilterEnter::OpenSelected(12)));
    }

    #[test]
    fn enter_after_arrows_falls_back_if_selection_is_not_single_and_visible() {
        let visible = [12, 4, 9];
        for selected in [HashSet::new(), HashSet::from([99]), HashSet::from([4, 9])] {
            assert_eq!(filter_enter_target(&visible, &selected, true, |_| false), Some(FilterEnter::SelectFirst));
            assert_eq!(filter_enter_target(&visible, &selected, true, |_| true), Some(FilterEnter::OpenFirst(12)));
        }
    }

    #[test]
    fn enter_with_no_results_does_nothing_even_after_arrows() {
        for arrow_used in [false, true] {
            assert_eq!(filter_enter_target(&[], &HashSet::new(), arrow_used, |_| panic!("no result")), None);
            assert_eq!(filter_enter_target(&[], &HashSet::from([4]), arrow_used, |_| panic!("no result")), None);
        }
    }

    #[test]
    fn enter_without_arrows_respects_single_click_for_the_first_item() {
        let visible = [12, 4, 9];
        let selected = HashSet::from([4]);
        // The predicate is the existing single-click policy for this entry.
        assert_eq!(filter_enter_target(&visible, &selected, false, |ei| ei == 12), Some(FilterEnter::OpenFirst(12)));
        assert_eq!(filter_enter_target(&visible, &selected, false, |ei| ei == 4), Some(FilterEnter::SelectFirst));
    }

    #[test]
    fn the_hand_shows_only_where_one_click_opens() {
        assert!(!hand_cursor(ClickPref::Never, true));
        assert!(!hand_cursor(ClickPref::Never, false));
        assert!(hand_cursor(ClickPref::Folders, true));
        assert!(!hand_cursor(ClickPref::Folders, false));
        assert!(hand_cursor(ClickPref::Always, true));
        assert!(hand_cursor(ClickPref::Always, false));
        // Home only (issue 3544): folder views stay double click, Home tiles open on one click.
        assert!(!hand_cursor(ClickPref::Home, true));
        assert!(!hand_cursor(ClickPref::Home, false));
        assert!(home_tile_opens_on_single_click(ClickPref::Home));
        assert!(home_tile_opens_on_single_click(ClickPref::Folders));
        assert!(home_tile_opens_on_single_click(ClickPref::Always));
        assert!(!home_tile_opens_on_single_click(ClickPref::Never));
    }

    #[test]
    fn only_an_open_ends_the_filter_session() {
        assert!(!FilterEnter::SelectFirst.opens());
        assert!(FilterEnter::OpenFirst(12).opens());
        assert!(FilterEnter::OpenSelected(4).opens());
    }
}

#[cfg(test)]
mod extend_selection_tests {
    use std::collections::HashSet;

    use super::{add_between, extend_range, remapped_place, select_between};

    #[test]
    fn ctrl_shift_adds_a_second_run_to_the_first() {
        let visible: Vec<u32> = (0..20).collect();
        let mut sel = HashSet::new();
        select_between(&mut sel, &visible, 1, 3);
        sel.insert(8); // a Ctrl click, the anchor goes there
        let cursor = add_between(&mut sel, &visible, 8, 11);
        let mut out: Vec<u32> = sel.into_iter().collect();
        out.sort_unstable();
        assert_eq!(out, [1, 2, 3, 8, 9, 10, 11]);
        assert_eq!(cursor, 11);
    }

    fn selected(from: usize, to: usize, n: u32) -> (Vec<u32>, usize) {
        let visible: Vec<u32> = (0..n).collect();
        let mut sel = HashSet::new();
        let cursor = select_between(&mut sel, &visible, from, to);
        let mut out: Vec<u32> = sel.into_iter().collect();
        out.sort_unstable();
        (out, cursor)
    }

    #[test]
    fn shift_home_and_shift_end_take_the_anchor_to_the_start_or_the_end() {
        assert_eq!(selected(5, 0, 20), ((0..=5).collect(), 0), "the selection runs up to the current item, which keeps the keyboard");
        assert_eq!(selected(5, 19, 20), ((5..20).collect(), 19));
        assert_eq!(selected(0, 19, 20), ((0..20).collect(), 19), "everything, from the first item");
    }

    #[test]
    fn an_extending_move_with_nothing_selected_takes_the_whole_list_or_only_the_end_it_reaches() {
        // (no anchor and no item under the keyboard: the edge the move comes from is the side it stops on)
        assert_eq!(selected(0, 0, 20), ((0..=0).collect(), 0));
        assert_eq!(selected(19, 19, 20), ((19..=19).collect(), 19));
        // one item in the list
        assert_eq!(selected(0, 0, 1), ((0..=0).collect(), 0));
        // nothing to select at all
        assert_eq!(selected(0, 0, 0), (vec![], 0));
    }

    #[test]
    fn a_range_given_either_way_round_is_the_same_selection() {
        assert_eq!(extend_range(2, 6), extend_range(6, 2));
        assert_eq!(extend_range(2, 6).collect::<Vec<_>>(), vec![2, 3, 4, 5, 6]);
        assert_eq!(extend_range(3, 3).collect::<Vec<_>>(), vec![3]);
    }

    #[test]
    fn the_keyboard_place_follows_its_file_when_the_shown_order_changes() {
        // Issue 2130: the selected file stood last and a new order put it first. The old place stayed last so Down did nothing.
        assert_eq!(remapped_place(Some((2, Some(2))), &[2, 1, 0]), Some(0));
        assert_eq!(remapped_place(Some((0, Some(0))), &[2, 1, 0]), Some(2));
        assert_eq!(remapped_place(Some((2, Some(2))), &[0, 1]), Some(1));
        assert_eq!(remapped_place(Some((2, Some(2))), &[]), None);
        assert_eq!(remapped_place(None, &[0, 1]), None);
    }

    #[test]
    fn shift_page_down_and_shift_page_up_take_a_page_of_items() {
        use super::PAGE_STEP;
        // (a page is what PageUp / PageDown move without Shift: 20 items)
        assert_eq!(PAGE_STEP, 20);
        assert_eq!(selected(5, 5 + PAGE_STEP as usize, 100), ((5..=25).collect(), 25), "the anchor and a page down, 21 items");
        assert_eq!(selected(50, 50 - PAGE_STEP as usize, 100), ((30..=50).collect(), 30));
        // near the end it stops at the last item rather than past it
        assert_eq!(selected(95, 99, 100), ((95..100).collect(), 99));
    }
}

fn is_second_click(click_count: usize) -> bool {
    click_count >= 2 && click_count % 2 == 0
}

fn completes_double(first: Option<&FirstClick>, load: u64, name: Option<&str>) -> bool {
    first.is_some_and(|f| f.load == load && f.name.as_deref() == name)
}

/// What Insert does in Total Commander's keys, for a list of `len` items whose keyboard cursor is `cursor`: which item to mark or
/// unmark and where the cursor goes, one item on (it stays on the last one). With nothing under the keyboard yet (a folder just
/// opened) nothing is marked: the cursor comes onto the first item, where the next Insert marks it. `None` for an empty list.
fn insert_step(cursor: Option<usize>, len: usize) -> Option<(Option<usize>, usize)> {
    let last = len.checked_sub(1)?;
    Some(match cursor {
        None => (None, 0),
        Some(c) => {
            let here = c.min(last);
            (Some(here), (here + 1).min(last))
        }
    })
}

/// What a move of the keyboard cursor (an arrow, Home / End, Page Up / Down) does to the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveSelection {
    /// The item the cursor lands on is selected alone (the list without Total Commander's keys, and the Columns view).
    Follow,
    /// The cursor moves alone and the selection, the marks included, stays (Ctrl held, as in Explorer; Total Commander's keys).
    Keep,
    /// Every mark and the selection are taken off, and the cursor moves (Settings → `tc_arrows_unmark`).
    Clear,
}

/// [`MoveSelection`] for a move with Ctrl held or not, in a list with Total Commander's keys (`tc_list`, not the Columns view) or
/// not, and Settings → `tc_arrows_unmark`. Shift's moves extend the selection and Insert marks and steps: neither comes here. Pure.
fn move_selection(ctrl: bool, tc_list: bool, unmark: bool) -> MoveSelection {
    match (ctrl, tc_list, unmark) {
        (true, ..) => MoveSelection::Keep,
        (false, false, _) => MoveSelection::Follow,
        (false, true, false) => MoveSelection::Keep,
        (false, true, true) => MoveSelection::Clear,
    }
}

/// The item Space marks in Total Commander's keys: the one under the cursor (a cursor left past the end by a shorter listing is the
/// last item), the first when nothing is under the keyboard yet; `None` for an empty list. Pure.
fn space_target(cursor: Option<usize>, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(cursor.map_or(0, |c| c.min(last)))
}

/// Marks `ei`, or takes its mark off; the other marks stay. Pure.
fn toggle_mark(selected: &mut HashSet<u32>, ei: u32) {
    if !selected.remove(&ei) {
        selected.insert(ei);
    }
}

/// * in Total Commander's keys: when any shown item is not marked, all of them are; when all are, no item is. Marks of items a filter
/// hides are dropped with the rest. Pure.
fn toggle_all(visible: &[u32], selected: &mut HashSet<u32>) {
    if !visible.is_empty() && visible.iter().all(|ei| selected.contains(ei)) {
        selected.clear();
    } else {
        *selected = visible.iter().copied().collect();
    }
}

/// Whether a row has the cursor's outline: the cursor on an item of several marked, or on one that is not marked after a walk; with
/// Total Commander's keys also on a marked one (the cursor and the mark are two things there). Pure.
fn cursor_outline(is_cursor: bool, marked: bool, marks: usize, walking: bool, tc: bool) -> bool {
    is_cursor && ((marked && marks > 1) || (walking && (!marked || tc)))
}

#[cfg(test)]
mod tc_marks_tests {
    use super::{cursor_outline, space_target, toggle_all, toggle_mark};
    use std::collections::HashSet;

    #[test]
    fn star_marks_all_then_all_off() {
        let visible = [3u32, 5, 8];
        let mut s: HashSet<u32> = HashSet::new();
        toggle_all(&visible, &mut s);
        assert_eq!(s.len(), 3, "nothing marked: all");
        toggle_all(&visible, &mut s);
        assert!(s.is_empty(), "all marked: none");
        s.insert(5);
        toggle_all(&visible, &mut s);
        assert_eq!(s.len(), 3, "some marked: all");
        // a mark of an item the filter hides does not count; the result is the shown ones
        let mut s: HashSet<u32> = [3, 5, 8, 99].into_iter().collect();
        toggle_all(&visible, &mut s);
        assert!(s.is_empty());
        let mut s: HashSet<u32> = HashSet::new();
        toggle_all(&[], &mut s);
        assert!(s.is_empty(), "an empty list stays empty");
    }

    #[test]
    fn space_toggles_only_the_item_under_the_cursor() {
        let mut s: HashSet<u32> = [1, 2].into_iter().collect();
        toggle_mark(&mut s, 2);
        assert_eq!(s, [1].into_iter().collect(), "the one is unmarked, the other stays");
        toggle_mark(&mut s, 4);
        assert_eq!(s.len(), 2);
        assert_eq!(space_target(Some(2), 5), Some(2));
        assert_eq!(space_target(None, 5), Some(0), "nothing under the keyboard: the first");
        assert_eq!(space_target(Some(9), 3), Some(2));
        assert_eq!(space_target(None, 0), None);
    }

    #[test]
    fn the_cursor_has_an_outline_on_a_marked_row_only_in_total_commanders_keys() {
        assert!(cursor_outline(true, true, 1, true, true), "TC: the cursor on the one marked item");
        assert!(!cursor_outline(true, true, 1, true, false), "upstream: one item selected, no outline");
        assert!(cursor_outline(true, true, 3, false, false), "several marked: as always");
        assert!(cursor_outline(true, false, 2, true, false), "a walk onto an unmarked item");
        assert!(!cursor_outline(false, true, 3, true, true), "not the cursor's row");
    }
}

#[cfg(test)]
mod move_selection_tests {
    use super::{MoveSelection, insert_step, move_selection};

    #[test]
    fn a_plain_move_takes_the_marks_off_only_with_the_setting() {
        assert_eq!(move_selection(false, false, false), MoveSelection::Follow, "upstream keys: the selection follows the cursor");
        assert_eq!(move_selection(false, false, true), MoveSelection::Follow, "the setting alone changes nothing without the keys");
        assert_eq!(move_selection(false, true, false), MoveSelection::Keep, "Total Commander: the marks stay");
        assert_eq!(move_selection(false, true, true), MoveSelection::Clear, "Total Commander with the setting: the marks go");
    }

    #[test]
    fn ctrl_moves_the_cursor_and_keeps_the_marks() {
        for (tc, unmark) in [(false, false), (true, false), (true, true), (false, true)] {
            assert_eq!(move_selection(true, tc, unmark), MoveSelection::Keep);
        }
        // Insert's own step is no move of this kind: it marks and steps, the other marks stay
        assert_eq!(insert_step(Some(1), 4), Some((Some(1), 2)));
    }
}

#[cfg(test)]
mod insert_key_tests {
    use super::insert_step;

    #[test]
    fn insert_marks_the_item_under_the_cursor_and_steps_on() {
        assert_eq!(insert_step(Some(2), 5), Some((Some(2), 3)));
        assert_eq!(insert_step(Some(4), 5), Some((Some(4), 4)), "the last item keeps the cursor");
        assert_eq!(insert_step(None, 5), Some((None, 0)), "nothing under the keyboard yet: it comes onto the first item, unmarked");
        // a cursor left past the end by a shorter listing is taken as the last item
        assert_eq!(insert_step(Some(9), 3), Some((Some(2), 2)));
        assert_eq!(insert_step(Some(0), 1), Some((Some(0), 0)));
        assert_eq!(insert_step(None, 0), None, "an empty list has nothing to mark");
    }
}

/// What a press does under Ctrl, decided before any state changes (discussion 3256).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlDouble {
    /// A folder: open it in a new tab, as a middle click does.
    NewTab,
    /// A file: fall through to the ordinary double-click open.
    OpenEntry,
    /// Not a Ctrl double click at all: the ordinary press handling applies.
    Ordinary,
}

/// Ctrl alone only picks items, as in Explorer, so the tab gesture is the second click of a pair (discussion 3256): a folder
/// opens in a new tab, while a file falls through to the ordinary open. An Open/Save picker is never intercepted, and neither
/// is the gesture when the user turned it off in Settings: then Ctrl keeps picking only, as in Explorer.
fn ctrl_double_action(enabled: bool, control: bool, double: bool, picking: bool, folderish: bool) -> CtrlDouble {
    if !(enabled && control && double && !picking) {
        CtrlDouble::Ordinary
    } else if folderish {
        CtrlDouble::NewTab
    } else {
        CtrlDouble::OpenEntry
    }
}

#[cfg(test)]
mod marquee_tests {
    use super::{can_marquee, marquee_reach, marquee_scroll_speed};

    #[test]
    fn an_empty_or_failed_listing_has_no_selection_box() {
        assert!(!can_marquee(false, 0));
        assert!(!can_marquee(true, 0));
        assert!(!can_marquee(true, 3));
        assert!(can_marquee(false, 1));
    }

    const AREA: (f32, f32, f32, f32) = (240., 130., 1000., 650.);

    #[test]
    fn inside_the_list_the_box_reaches_the_pointer_and_nothing_scrolls() {
        assert_eq!(marquee_reach((500., 300.), AREA), ((500., 300.), 0.));
        assert_eq!(marquee_scroll_speed(0.), 0.);
    }

    #[test]
    fn beside_the_list_the_box_stops_at_its_edge() {
        // over the sidebar, and right of the window
        assert_eq!(marquee_reach((40., 300.), AREA), ((240., 300.), 0.));
        assert_eq!(marquee_reach((1900., 300.), AREA), ((1000., 300.), 0.));
    }

    #[test]
    fn above_and_below_the_list_it_stops_at_the_edge_and_the_list_scrolls_that_way() {
        let (at, over) = marquee_reach((500., 100.), AREA);
        assert_eq!((at, over), ((500., 130.), -30.));
        assert!(marquee_scroll_speed(over) < 0., "up");
        let (at, over) = marquee_reach((-20., 900.), AREA);
        assert_eq!((at, over), ((240., 650.), 250.));
        assert!(marquee_scroll_speed(over) > 0., "down");
        // quicker the further out, within limits
        assert!(marquee_scroll_speed(200.) > marquee_scroll_speed(30.));
        assert_eq!(marquee_scroll_speed(1.), 240.);
        assert_eq!(marquee_scroll_speed(-5000.), -3000.);
    }
}

#[cfg(test)]
mod column_tests {
    use std::path::{Path, PathBuf};

    use super::column_ancestors;

    fn dirs(cur: &str, root: Option<&str>) -> Vec<PathBuf> {
        column_ancestors(Path::new(cur), root.map(Path::new))
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn refresh_discards_a_side_column_read_from_before_an_external_rename() {
        let dir = std::env::temp_dir().join(format!("rf-column-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let old = dir.join("培训");
        let new = dir.join("公众号推文");
        let child = "20261209 思考深度和上下文怎么选";
        let names = |path: &Path| {
            let mut names = Vec::new();
            rf_win::list_dir(path, 4096, &|| false, &mut |batch| {
                names.extend(batch.into_iter().map(|e| e.name.to_string()));
            }).unwrap();
            names
        };
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(&old).unwrap();
        let mut reads = super::ColumnReads::default();
        let before = reads.start(&dir).unwrap();
        let stale = names(&dir);
        std::fs::rename(&old, &new).unwrap();
        std::fs::create_dir(new.join(child)).unwrap();

        // F5 while the old result is still on its way to the UI.
        reads.invalidate();
        let after = reads.start(&dir).unwrap();
        assert_eq!(stale, ["培训"]);
        assert!(!reads.finish(&dir, before));
        assert!(reads.start(&dir).is_none(), "the new read is still pending");
        assert!(reads.finish(&dir, after));
        assert_eq!(names(&dir), ["公众号推文"]);
        assert_eq!(names(&new), [child]);
        std::fs::remove_dir(new.join(child)).unwrap();
        std::fs::remove_dir(new).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn column_reads_forget_only_the_updated_folder() {
        let mut reads = super::ColumnReads::default();
        let a = PathBuf::from("a");
        let b = PathBuf::from("b");
        let stale_a = reads.start(&a).unwrap();
        let keep_b = reads.start(&b).unwrap();

        reads.forget(&a);
        assert!(!reads.finish(&a, stale_a));
        let fresh_a = reads.start(&a).unwrap();
        assert!(reads.finish(&b, keep_b));
        assert!(reads.finish(&a, fresh_a));
    }

    #[test]
    fn two_folders_above_the_lists_own_where_no_column_stands_yet() {
        assert_eq!(dirs("C:/a/b/c/d", None), paths(&["C:/a/b", "C:/a/b/c"]));
        assert_eq!(dirs("C:/a", None), paths(&["C:/"]));
        assert_eq!(dirs("C:/", None), paths(&[]));
        assert_eq!(dirs("C:/a/b/c/d", Some("D:/x")), paths(&["C:/a/b", "C:/a/b/c"]), "another place");
    }

    #[test]
    fn the_leftmost_column_stays_while_the_list_is_in_it_or_under_it() {
        // a click in the first column: its folder is the list's now, and it is still the first column
        assert_eq!(dirs("C:/a/b", Some("C:/a/b")), paths(&[]));
        // a click in the second one
        assert_eq!(dirs("C:/a/b/c", Some("C:/a/b")), paths(&["C:/a/b"]));
        // going deeper adds columns on the right
        assert_eq!(dirs("C:/a/b/c/d/e", Some("C:/a/b")), paths(&["C:/a/b", "C:/a/b/c", "C:/a/b/c/d"]));
        // going up past it starts again
        assert_eq!(dirs("C:/a", Some("C:/a/b")), paths(&["C:/"]));
    }

    #[test]
    fn far_under_the_leftmost_column_the_columns_start_again() {
        assert_eq!(dirs("C:/1/2/3/4/5/6", Some("C:/")).len(), 6);
        assert_eq!(dirs("C:/1/2/3/4/5/6/7", Some("C:/")), paths(&["C:/1/2/3/4/5", "C:/1/2/3/4/5/6"]));
    }
}

#[cfg(test)]
mod double_click_tests {
    use super::{CtrlDouble, FirstClick, completes_double, ctrl_double_action, is_second_click};

    #[test]
    fn quick_clicks_pair_up_as_windows_counts_them() {
        assert_eq!((1..=6).map(is_second_click).collect::<Vec<_>>(), [false, true, false, true, false, true]);
    }

    fn first(load: u64, name: Option<&str>) -> FirstClick {
        FirstClick { load, name: name.map(Into::into) }
    }

    #[test]
    fn a_double_click_is_two_clicks_on_the_same_thing_in_the_same_listing() {
        let on_msi = first(7, Some("MSI"));
        assert!(completes_double(Some(&on_msi), 7, Some("MSI")));
        // the first click was made before this listing was shown (it opened the drive from the Home page)
        assert!(!completes_double(Some(&on_msi), 8, Some("MSI")));
        assert!(!completes_double(None, 8, Some("MSI")), "no first click here at all");
        // the same listing, another entry (the list moved under the pointer between the clicks)
        assert!(!completes_double(Some(&on_msi), 7, Some("Program Files")));
        // the empty area: both clicks on it, in this listing
        let on_empty = first(7, None);
        assert!(completes_double(Some(&on_empty), 7, None));
        assert!(!completes_double(Some(&on_empty), 8, None), "the folder was just opened: it is not left again");
        assert!(!completes_double(Some(&on_msi), 7, None) && !completes_double(Some(&on_empty), 7, Some("MSI")), "a row and the empty area are not the same thing");
    }

    #[test]
    fn ctrl_double_on_a_folder_opens_a_new_tab_discussion_3256() {
        assert_eq!(ctrl_double_action(true, true, true, false, true), CtrlDouble::NewTab, "discussion 3256: Ctrl+double-click on a folder opens a new tab");
    }

    #[test]
    fn ctrl_double_on_a_file_falls_through_to_the_ordinary_open_discussion_3256() {
        assert_eq!(ctrl_double_action(true, true, true, false, false), CtrlDouble::OpenEntry, "discussion 3256: Ctrl+double-click on a file is the ordinary open");
    }

    #[test]
    fn ctrl_double_in_a_picker_is_not_intercepted_discussion_3256() {
        assert_eq!(ctrl_double_action(true, true, true, true, true), CtrlDouble::Ordinary, "discussion 3256: an Open/Save picker keeps its ordinary behaviour");
        assert_eq!(ctrl_double_action(true, true, true, true, false), CtrlDouble::Ordinary, "discussion 3256: an Open/Save picker keeps its ordinary behaviour");
    }

    #[test]
    fn without_ctrl_there_is_no_ctrl_double_gesture_discussion_3256() {
        assert_eq!(ctrl_double_action(true, false, true, false, true), CtrlDouble::Ordinary, "discussion 3256: a plain double-click is not a Ctrl gesture");
        assert_eq!(ctrl_double_action(true, false, true, false, false), CtrlDouble::Ordinary, "discussion 3256: a plain double-click is not a Ctrl gesture");
    }

    #[test]
    fn ctrl_double_needs_the_second_click_a_single_ctrl_click_only_picks_discussion_3256() {
        assert_eq!(ctrl_double_action(true, true, false, false, true), CtrlDouble::Ordinary, "discussion 3256: Ctrl alone only picks items, as in Explorer");
        assert_eq!(ctrl_double_action(true, true, false, false, false), CtrlDouble::Ordinary, "discussion 3256: Ctrl alone only picks items, as in Explorer");
    }

    #[test]
    fn ctrl_double_turned_off_in_settings_is_no_gesture_discussion_3256() {
        assert_eq!(ctrl_double_action(false, true, true, false, true), CtrlDouble::Ordinary, "discussion 3256: with the gesture off, Ctrl+double-click on a folder only picks, as in Explorer");
        assert_eq!(ctrl_double_action(false, true, true, false, false), CtrlDouble::Ordinary, "discussion 3256: with the gesture off, Ctrl+double-click on a file is not intercepted either");
    }
}

#[cfg(test)]
mod known_kind_tests {
    use super::{KnownKind, known_kind};
    use rf_win::known::KnownFolder;

    #[test]
    fn pictures_and_downloads_are_recognised() {
        let (Some(pics), Some(dl)) = (KnownFolder::Pictures.path(), KnownFolder::Downloads.path()) else { return };
        assert_eq!(known_kind(&pics), Some(KnownKind::Pictures));
        assert_eq!(known_kind(&pics.join("Screenshots")), Some(KnownKind::Pictures));
        assert_eq!(known_kind(&dl), Some(KnownKind::Downloads));
        // only Downloads itself gets date groups, not the folders inside it
        assert_eq!(known_kind(&dl.join("project")), None);
        // a sibling whose name starts the same is not inside Pictures
        let sibling = std::path::PathBuf::from(format!("{} old", pics.display()));
        assert_eq!(known_kind(&sibling), None);
    }
}

fn tagged_hit(
    path: &Path,
    kind: rf_core::EntryKind,
    size: u64,
    modified_ms: i64,
    created_ms: i64,
    attrs: u32,
) -> (Entry, Arc<Path>) {
    use std::path::{Component, Prefix};

    let name = path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
    let parent = path.parent();
    let mut entry = Entry::new(&name, kind, size, modified_ms, created_ms, attrs);
    // A UNC root keeps the share name in its prefix. It's only a label: path_of
    // joins the entry's real name to the stored path, which already includes the share.
    if parent.is_none()
        && name.is_empty()
        && let Some(Component::Prefix(prefix)) = path.components().next()
        && let Prefix::UNC(_, share) | Prefix::VerbatimUNC(_, share) = prefix.kind()
        && !share.is_empty()
    {
        entry.label = Some(Arc::from(share.to_string_lossy().as_ref()));
    }
    (entry, parent.unwrap_or(path).into())
}

#[cfg(test)]
mod tagged_hit_tests {
    use super::{Path, tagged_hit};
    use rf_core::EntryKind;

    #[test]
    fn unc_share_roots_show_the_share_without_adding_a_path_component() {
        for path in [
            r"\\server\share",
            r"\\server\share\",
            r"\\?\UNC\server\share",
            r"\\?\UNC\server\share\",
        ] {
            let path = Path::new(path);
            let (entry, parent) = tagged_hit(path, EntryKind::Dir, 0, 0, 0, 0);
            assert_eq!(entry.shown(), "share", "{path:?}");
            assert!(entry.name.is_empty(), "{path:?}");
            assert_eq!(parent.as_os_str(), path.as_os_str());
        }
    }

    #[test]
    fn tagged_items_with_a_filename_keep_it() {
        for (path, name) in [(r"\\server\share\reports", "reports"), (r"D:\reports", "reports")] {
            let path = Path::new(path);
            let (entry, parent) = tagged_hit(path, EntryKind::Dir, 0, 0, 0, 0);
            assert_eq!(entry.shown(), name);
            assert!(entry.label.is_none());
            assert_eq!(parent.join(&*entry.name), path);
        }
    }
}

/// Name-index hits to rows: each path is looked up (size, dates, attributes) on 8 threads, 2 000
/// at a time, and sent in order; paths gone since they were indexed are left out. Returns how
/// many were sent.
fn send_index_hits(paths: &[PathBuf], tx: &mpsc::UnboundedSender<Msg>, cancel: &AtomicBool) -> usize {
    #[cfg(windows)]
    use std::os::windows::fs::MetadataExt;
    let ms = |t: std::io::Result<std::time::SystemTime>| t.ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64);
    let row = |p: &PathBuf| -> Option<(Entry, Arc<std::path::Path>)> {
        let m = std::fs::symlink_metadata(p).ok()?;
        let kind = if m.is_dir() { rf_core::EntryKind::Dir } else { rf_core::EntryKind::File };
        let name = p.file_name()?.to_string_lossy().into_owned();
        let parent: Arc<std::path::Path> = p.parent().unwrap_or(p).into();
        #[cfg(windows)]
        let attrs = m.file_attributes();
        #[cfg(not(windows))]
        let attrs = 0u32;
        Some((Entry::new(&name, kind, if m.is_dir() { 0 } else { m.len() }, ms(m.modified()), ms(m.created()), attrs), parent))
    };
    let mut sent = 0usize;
    for batch in paths.chunks(2000) {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let per = batch.len().div_ceil(8).max(1);
        let parts: Vec<Vec<(Entry, Arc<std::path::Path>)>> = std::thread::scope(|s| {
            let handles: Vec<_> = batch.chunks(per).map(|c| s.spawn(move || c.iter().filter_map(row).collect::<Vec<_>>())).collect();
            handles.into_iter().map(|h| h.join().unwrap_or_default()).collect()
        });
        let (es, ps): (Vec<Entry>, Vec<Arc<std::path::Path>>) = parts.into_iter().flatten().unzip();
        sent += es.len();
        let _ = tx.unbounded_send(Msg::Hits(es, ps));
    }
    sent
}

#[cfg(test)]
mod rename_name_tests {
    use super::{ExtDisplay, row_name, shown_name, shown_new_name};
    use rf_core::{Entry, EntryKind};
    use std::sync::Arc;

    fn file(name: &str) -> Entry {
        Entry::new(name, EntryKind::File, 0, 0, 0, 0)
    }

    fn dir(name: &str) -> Entry {
        Entry::new(name, EntryKind::Dir, 0, 0, 0, 0)
    }

    /// The name a row shows while its rename is under way is what an entry of that name would show: whole, or without its
    /// extension when extensions are hidden (a folder and a name that is all extension keep theirs).
    #[test]
    fn the_new_name_of_a_rename_is_shown_as_an_entry_of_that_name_would_be() {
        let all = ExtDisplay { show: true, hide_shortcuts: false };
        let none = ExtDisplay { show: false, hide_shortcuts: false };
        let no_links = ExtDisplay { show: true, hide_shortcuts: true };

        assert_eq!(shown_new_name("report.pdf", false, all), "report.pdf");
        assert_eq!(shown_new_name("report.pdf", false, none), "report");
        assert_eq!(shown_new_name("archive.tar.gz", false, none), "archive.tar");
        assert_eq!(shown_new_name(".gitignore", false, none), ".gitignore");
        assert_eq!(shown_new_name("folder.v2", true, none), "folder.v2");
        assert_eq!(shown_new_name("noext", false, none), "noext");
        assert_eq!(shown_new_name("ends.", false, none), "ends.");

        assert_eq!(shown_new_name("4-Media.lnk", false, all), "4-Media.lnk");
        assert_eq!(shown_new_name("4-Media.lnk", false, no_links), "4-Media");
        assert_eq!(shown_new_name("Site.URL", false, no_links), "Site");
        assert_eq!(shown_new_name("Tool.appref-ms", false, no_links), "Tool");
        assert_eq!(shown_new_name("My.App.lnk", false, no_links), "My.App");
        assert_eq!(shown_new_name("report.pdf", false, no_links), "report.pdf");
        assert_eq!(shown_new_name("folder.lnk", true, no_links), "folder.lnk");
        assert_eq!(shown_new_name(".lnk", false, no_links), ".lnk");
    }

    #[test]
    fn shortcut_extensions_hide_only_when_opted_in() {
        let all = ExtDisplay { show: true, hide_shortcuts: false };
        let no_links = ExtDisplay { show: true, hide_shortcuts: true };
        let none = ExtDisplay { show: false, hide_shortcuts: true };

        assert_eq!(shown_name(&file("4-Media.lnk"), all), "4-Media.lnk");
        assert_eq!(shown_name(&file("4-Media.lnk"), no_links), "4-Media");
        assert_eq!(shown_name(&file("Site.URL"), no_links), "Site");
        assert_eq!(shown_name(&file("Old.pif"), no_links), "Old");
        assert_eq!(shown_name(&file("Tool.appref-ms"), no_links), "Tool");
        assert_eq!(shown_name(&file("report.pdf"), no_links), "report.pdf");
        assert_eq!(shown_name(&dir("dir.lnk"), no_links), "dir.lnk");
        assert_eq!(shown_name(&file(".lnk"), no_links), ".lnk");
        assert_eq!(shown_name(&file("report.pdf"), none), "report");
        assert_eq!(shown_name(&file("4-Media.lnk"), none), "4-Media");

        let renamed: (Arc<str>, Arc<str>) = ("4-Media.lnk".into(), "5-Media.lnk".into());
        assert_eq!(row_name(&file("4-Media.lnk"), no_links, Some(&renamed)), "5-Media");
    }
}

/// An item's icon with Explorer's link arrow at its lower left when the item is a symbolic link or a junction (issue 50): a small
/// light square with a blue arrow, as Explorer draws it, so it reads the same in a light and a dark list. The icon keeps its place
/// and size; a plain item's icon is returned as it is.
/// The square another program's overlay picture is drawn in, at the bottom left of an icon drawn `size` wide.
fn overlay_box(size: Pixels) -> Pixels {
    size.min(px(48.))
}

/// `icon` with the marks drawn over it: another program's overlay (`overlay`, icon-sized with its mark in a corner, as Explorer draws
/// it) and the arrow of a symbolic link or junction (`link`).
/// An unfinished download's file (`.hdpart`) shows how far it is: a thin molten bar under its icon.
/// The icon of a hidden, online-only or cut item, drawn faded as Explorer draws it (issue 201: only the name was faded). `size` is
/// the square the icon is drawn in: the box that fades it is exactly that square. (Without a size of its own the box let a picture
/// that is taller than wide grow out of its tile, over the names and the row below: issue 298.)
fn faded(icon: AnyElement, dim: bool, size: Pixels) -> AnyElement {
    if !dim {
        return icon;
    }
    div().flex().flex_shrink_0().size(size).items_center().justify_center().overflow_hidden().opacity(0.5).child(icon).into_any_element()
}

fn download_marked(icon: AnyElement, frac: Option<f32>) -> AnyElement {
    let Some(f) = frac else { return icon };
    div()
        .relative()
        .flex_shrink_0()
        .child(icon)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(-3.))
                .h(px(2.))
                .rounded_full()
                .bg(gpui::rgba(0x8080_8055))
                .child(div().h_full().rounded_full().bg(crate::downloads_view::ember()).w(relative(f.clamp(0.02, 1.)))),
        )
        .into_any_element()
}

fn link_marked(icon: AnyElement, size: Pixels, link: bool, overlay: Option<Arc<gpui::RenderImage>>) -> AnyElement {
    if !link && overlay.is_none() {
        return icon;
    }
    let s = (size * 0.3).max(px(8.)).min(px(22.));
    div()
        .relative()
        .flex_shrink_0()
        .size(size)
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
        // (in the corner of a big tile at most a 48 px icon's overlay: drawn the tile's size, a mark meant for a small corner covered
        // half the folder)
        .when_some(overlay, |d, im| d.child(img(im).absolute().left_0().bottom_0().size(overlay_box(size))))
        .when(link && !crate::settings::shortcut_arrows_hidden(), |d| d.child(
            div()
                .absolute()
                .left(px(-1.))
                .bottom(px(-1.))
                .size(s)
                .rounded(px(2.))
                .bg(gpui::rgb(0xFFFFFF))
                .border_1()
                .border_color(gpui::rgba(0x0000_0040))
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(L::ArrowUpRight).size(s * 0.85).text_color(gpui::rgb(0x1A73E8))),
        ))
        .into_any_element()
}

impl FolderView {
    /// Every shown item selected (the toolbar's "…" menu; Ctrl+A does the same through its action).
    pub(crate) fn select_all_items(&mut self, cx: &mut Context<Self>) {
        self.selected = self.visible.iter().copied().collect();
        self.focus_walk = false;
        cx.notify();
    }

    /// Nothing selected; the cursor stays where it is.
    pub(crate) fn select_no_items(&mut self, cx: &mut Context<Self>) {
        self.selected.clear();
        self.focus_walk = false;
        cx.notify();
    }

    /// The shown items of the selected items' types become the selection: the same extensions (in any case), and the folders when
    /// a folder is selected (discussion 906: "selecting the files of the same type").
    pub(crate) fn select_same_type(&mut self, cx: &mut Context<Self>) {
        let key = |e: &rf_core::entry::Entry| same_type_key(&e.name, e.is_dir());
        let kinds: HashSet<Option<String>> = self.selected.iter().filter_map(|&i| self.entries.get(i as usize)).map(key).collect();
        if kinds.is_empty() {
            return;
        }
        self.selected = self.visible.iter().copied().filter(|&i| self.entries.get(i as usize).is_some_and(|e| kinds.contains(&key(e)))).collect();
        self.focus_walk = false;
        cx.notify();
    }

    /// The shown items that were not selected become the selection.
    pub(crate) fn invert_selected_items(&mut self, cx: &mut Context<Self>) {
        let next: HashSet<u32> = self.visible.iter().copied().filter(|i| !self.selected.contains(i)).collect();
        self.selected = next;
        self.focus_walk = false;
        cx.notify();
    }
}

/// What counts as "the same type" for [`FolderView::select_same_type`]: a folder is `None`, a file its extension in lower case ("" for
/// none).
fn same_type_key(name: &str, is_dir: bool) -> Option<String> {
    if is_dir {
        return None;
    }
    Some(std::path::Path::new(name).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default())
}

#[cfg(test)]
mod same_type_tests {
    use super::same_type_key;

    #[test]
    fn the_same_type_is_the_extension_in_any_case_and_folders_are_one_kind() {
        assert_eq!(same_type_key("a.JPG", false), same_type_key("b.jpg", false));
        assert_ne!(same_type_key("a.jpg", false), same_type_key("a.jpeg", false));
        assert_eq!(same_type_key("Makefile", false), Some(String::new()));
        assert_eq!(same_type_key("photos.2024", true), None, "a folder's dot is no extension");
        assert_eq!(same_type_key("archive.tar.gz", false), Some("gz".into()));
    }
}

/// Use the rendered path, so a refresh during a drag cannot retarget it by shifting row indices.
///
/// `spring`: the view that opens the folder when files rest on it (`spring_load`, Settings); `None` where a folder row is not a place
/// to go to (the Miller columns, where a folder is a selection of its column).
fn file_drop_target(row: Stateful<Div>, target: PathBuf, is_dir: bool, p: &Palette, spring: Option<WeakEntity<FolderView>>) -> Stateful<Div> {
    let program = !is_dir && crate::program_launch::accepts_program(&target);
    if !is_dir && !program && !crate::program_launch::takes_drops(&target) {
        return row;
    }
    let (color, border) = (p.selection, p.accent);
    let hover_target = target.clone();
    let slot = spring.as_ref().map(|v| crate::spring_load::Slot::List(v.entity_id()));
    row.drag_over::<ExternalPaths>(move |s, paths, _, cx| {
        if valid_item_drop(paths.paths(), &hover_target, is_dir) {
            let bg = match slot {
                Some(slot) => crate::spring_load::cue(slot, &hover_target, color, border, cx),
                None => color,
            };
            s.bg(bg).border_1().border_color(border)
        } else if is_dir && let Some(slot) = slot && let Some(bg) = crate::spring_load::active_cue(slot, &hover_target, border, cx) {
            s.bg(bg).border_1().border_color(border)
        } else {
            s
        }
    })
    .on_drag_move::<ExternalPaths>({
        let target = target.clone();
        move |ev, window, cx| {
            let inside = ev.bounds.contains(&ev.event.position);
            if is_dir && let Some(view) = &spring {
                let open = {
                    let (view, dir) = (view.clone(), target.clone());
                    move |_: &mut Window, cx: &mut App| {
                        let _ = view.update(cx, |v, cx| v.navigate(Location::Path(dir.clone()), cx));
                    }
                };
                crate::spring_load::hover(crate::spring_load::Slot::List(view.entity_id()), &target, ev, inside, window, cx, &open);
            }
            if !inside {
                return;
            }
            if is_dir {
                show_drop_effect(ev.drag(cx).paths(), &target);
            } else {
                gpui_platform_windows::dnd_hint::set(gpui_platform_windows::dnd_hint::COPY);
            }
            if let Some(view) = &spring {
                let paths = ev.drag(cx).paths();
                if valid_item_drop(paths, &target, is_dir)
                    || (is_dir && crate::spring_load::can_open(paths, &target))
                {
                    let _ = view.update(cx, |v, _| v.ring.note_target(Instant::now()));
                }
            }
        }
    })
    .on_drop(move |paths: &ExternalPaths, window, cx| {
        if !valid_item_drop(paths.paths(), &target, is_dir) {
            return;
        }
        if is_dir {
            crate::workspace::drop_files(paths, target.clone(), cx);
        } else if program {
            crate::ops::drop_on_program(target.clone(), paths.paths().to_vec(), window, cx);
        } else {
            crate::ops::drop_on_handler(target.clone(), paths.paths().to_vec(), window, cx);
        }
    })
}

fn valid_item_drop(sources: &[PathBuf], target: &std::path::Path, is_dir: bool) -> bool {
    !sources.is_empty() && if is_dir {
        !rf_win::dnd::is_invalid_drop(sources, target)
    } else {
        !sources.iter().any(|p| p.as_os_str().eq_ignore_ascii_case(target.as_os_str()))
    }
}

/// Whether the keyboard is on the ".." row: it was put there and no item has the cursor since. Marked items let it stay only in
/// Total Commander's keys (`tc_keys`), where the cursor moves over the marks; otherwise a selection means the keyboard is on items.
fn parent_row_holds_keyboard(put_there: bool, no_cursor: bool, no_marks: bool, tc_keys: bool, not_renaming: bool) -> bool {
    put_there && no_cursor && (no_marks || tc_keys) && not_renaming
}

/// Whether a list shows the ".." row (Settings → `parent_row`, a Total Commander habit): in a real folder, whose Up goes somewhere
/// (the drive's root goes to This PC, a share to its server, an archive's top to the folder it is in). Not in search results, the
/// Recycle Bin, a shell place (a phone, This PC) or Home, where Up is no step to a folder above.
fn shows_parent_row(on: bool, loc: &Location) -> bool {
    on && matches!(loc, Location::Path(_)) && loc.parent().is_some()
}

#[cfg(test)]
mod parent_row_tests {
    use super::{parent_row_holds_keyboard, shows_parent_row};
    use rf_core::Location;
    use std::path::PathBuf;

    #[test]
    fn the_parent_row_is_shown_only_in_a_folder_with_somewhere_to_go_up_to() {
        let folder = Location::Path(PathBuf::from(r"C:\Users\me\Documents"));
        assert!(shows_parent_row(true, &folder));
        assert!(!shows_parent_row(false, &folder), "off by default: the setting decides");
        // a drive's root goes up to This PC, as the Up button does
        assert!(shows_parent_row(true, &Location::Path(PathBuf::from(r"C:\"))));
        assert!(!shows_parent_row(true, &Location::Home));
        assert!(!shows_parent_row(true, &Location::RecycleBin));
        let search = Location::Search { root: PathBuf::from(r"C:\Users"), query: "x".into() };
        assert!(!shows_parent_row(true, &search), "search results are no folder");
    }

    /// With Total Commander's keys, Up from the first item puts the keyboard on ".." although items are marked (the marks stay);
    /// without them a selection still means the keyboard is on items.
    #[test]
    fn the_parent_row_keeps_the_keyboard_over_marks_only_in_total_commanders_keys() {
        // put there, no cursor, nothing marked: held with or without the keys
        assert!(parent_row_holds_keyboard(true, true, true, false, true));
        assert!(parent_row_holds_keyboard(true, true, true, true, true));
        // items marked: held in Total Commander's keys, not otherwise
        assert!(parent_row_holds_keyboard(true, true, false, true, true));
        assert!(!parent_row_holds_keyboard(true, true, false, false, true));
        // an item with the cursor, a rename, or never put there: not held
        assert!(!parent_row_holds_keyboard(true, false, false, true, true));
        assert!(!parent_row_holds_keyboard(true, true, true, true, false));
        assert!(!parent_row_holds_keyboard(false, true, true, true, true));
    }
}

#[cfg(test)]
mod file_drop_tests {
    use super::valid_item_drop;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_child_folder_or_program_accepts_a_file_but_never_itself() {
        let file = PathBuf::from(r"C:\files\report.txt");
        let folder = Path::new(r"C:\files\sub");
        let program = Path::new(r"C:\files\sign.EXE");
        assert!(valid_item_drop(std::slice::from_ref(&file), folder, true));
        assert!(valid_item_drop(&[file], program, false));
        assert!(!valid_item_drop(&[folder.to_path_buf()], folder, true));
        assert!(!valid_item_drop(&[PathBuf::from(r"c:\files\SIGN.exe")], program, false));
    }
}

/// Tells Windows which effect to show under the pointer ("Move to", "Copy to") for files dragged over a drop target whose folder is
/// `dir`: what the drop will do there (`rf_win::dnd::default_transfer`: the same drive moves, another drive copies). Every drop target
/// says it for its own folder (issue 54: dragging from W: onto the tree's D: row said "Move" and copied: the tree said nothing, and
/// the list's last word, W: onto W:, stayed).
pub(crate) fn show_drop_effect(paths: &[PathBuf], dir: &std::path::Path) {
    // (the convert ring, while open, says what a drop does: a copy over a format, nothing in its middle)
    if crate::convert_ring::is_open() {
        return;
    }
    let t = rf_win::dnd::default_transfer(paths, dir, false, false);
    log::debug!("drag over {}: {t:?} ({} item(s), the first {:?})", dir.display(), paths.len(), paths.first());
    gpui_platform_windows::dnd_hint::set(match t {
        rf_win::fileops::Transfer::Move => gpui_platform_windows::dnd_hint::MOVE,
        rf_win::fileops::Transfer::Copy => gpui_platform_windows::dnd_hint::COPY,
    });
}

/// [`show_drop_effect`] as a drag-move listener of a drop target, for the moves over it.
pub(crate) fn drop_effect_over(dir: PathBuf) -> impl Fn(&DragMoveEvent<ExternalPaths>, &mut Window, &mut App) + 'static {
    move |ev, _, cx| {
        if ev.bounds.contains(&ev.event.position) {
            show_drop_effect(ev.drag(cx).paths(), &dir);
        }
    }
}

/// The wheel's travel (in pixels; one notch counts as this much) that makes one size step with Ctrl held.
const ZOOM_STEP: f32 = 40.0;

/// How much a touchpad pinch's relative scale change (Direct Manipulation reports the ratio to the previous update, minus 1)
/// must add up to before it makes one size step (issue 2858). A real pinch moves the scale by a few percent per update and
/// by a good deal over the gesture, so this is a small fraction of a full doubling.
const PINCH_STEP: f32 = 0.12;

/// One pinch's worth of steps: `acc` plus `delta` (the relative scale change, positive when spreading) turned into whole
/// steps of [`PINCH_STEP`], and the remainder kept for the next update. The remainder is always under one step, so a pinch
/// that runs past the largest (or smallest) size banks nothing: the extra steps are dropped by `zoom`'s own clamp, and the
/// next pinch back starts from under a step. Pure, so it can be tested without a window (issue 2858).
fn pinch_steps(acc: f32, delta: f32) -> (Vec<i32>, f32) {
    let total = acc + delta;
    let mut steps = Vec::new();
    let mut rest = total;
    while rest >= PINCH_STEP {
        steps.push(1);
        rest -= PINCH_STEP;
    }
    while rest <= -PINCH_STEP {
        steps.push(-1);
        rest += PINCH_STEP;
    }
    (steps, rest)
}

#[cfg(test)]
mod pinch_tests {
    use super::{PINCH_STEP, pinch_steps};

    /// Issue 2858: a pinch that spreads by a step's worth or more zooms in by that many sizes; a small one banks.
    #[test]
    fn a_spread_of_one_step_makes_one_size_step_and_a_small_one_banks() {
        let (steps, rest) = pinch_steps(0.0, PINCH_STEP);
        assert_eq!(steps, vec![1]);
        assert!(rest.abs() < 1e-6, "{rest}");
        let (steps, rest) = pinch_steps(0.0, PINCH_STEP / 2.0);
        assert!(steps.is_empty(), "{steps:?}");
        assert!((rest - PINCH_STEP / 2.0).abs() < 1e-6, "{rest}");
        // and the banked half plus another half makes the step
        let (steps, rest) = pinch_steps(rest, PINCH_STEP / 2.0);
        assert_eq!(steps, vec![1]);
        assert!(rest.abs() < 1e-6, "{rest}");
    }

    /// Issue 2858: pinching in (toward a smaller size) is the mirror image.
    #[test]
    fn a_pinch_in_is_the_mirror_image() {
        let (steps, rest) = pinch_steps(0.0, -PINCH_STEP * 2.5);
        assert_eq!(steps, vec![-1, -1]);
        assert!((rest + PINCH_STEP / 2.0).abs() < 1e-6, "{rest}");
    }

    /// Issue 2858: the remainder is always under one step, so a pinch that runs past the largest size banks no credit
    /// the next pinch back has to work off: one step back in undoes one size step.
    #[test]
    fn the_remainder_stays_under_one_step() {
        let (steps, rest) = pinch_steps(0.0, PINCH_STEP * 2.5);
        assert_eq!(steps, vec![1, 1]);
        assert!(rest.abs() < PINCH_STEP, "{rest}");
        // +2.5 steps banked 0.06; pinching back by 0.6 of a step only crosses zero, so no size step yet --
        // and one more step back crosses the threshold the other way.
        let (steps, rest) = pinch_steps(rest, -PINCH_STEP * 0.6);
        assert!(steps.is_empty(), "{steps:?}");
        assert!((rest + PINCH_STEP * 0.1).abs() < 1e-6, "{rest}");
        let (steps, _) = pinch_steps(rest, -PINCH_STEP);
        assert_eq!(steps, vec![-1]);
    }
}

/// The step the Up and Down keys take in the Photos layout, where a row holds any number of items: no other step (a page is 20 or
/// so) is as big, so `next_index` knows it for "the picture below / above".
const PHOTO_ROW_STEP: isize = 1 << 20;

/// How long a Windows Search query may give nothing before the disk is walked instead (issue 67). A query that answers at all is
/// waited for to its end.
const WSEARCH_SILENCE: Duration = Duration::from_secs(8);

/// Runs `f` on a thread of its own and waits for its answer at most `limit`; `None` when it did not come in time (the thread is
/// left to end by itself).
fn within<T: Send + 'static>(limit: Duration, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name("rf-within".into()).spawn(move || {
        let _ = tx.send(f());
    }).ok()?;
    rx.recv_timeout(limit).ok()
}

#[cfg(test)]
mod grid_units_tests {
    use super::{GridUnit, Row, grid_units};

    fn rows(groups: &[(&str, usize)]) -> Vec<Row> {
        let mut out = Vec::new();
        let mut vi = 0;
        for (label, n) in groups {
            out.push(Row::Header((*label).to_string().into(), *n));
            for _ in 0..*n {
                out.push(Row::Item(vi));
                vi += 1;
            }
        }
        out
    }

    #[test]
    fn a_group_heading_selects_only_its_visible_files() {
        let mut r = rows(&[("Today", 2)]);
        r.push(Row::Header("Folded".to_string().into(), 5));
        r.extend([Row::Header("Yesterday".to_string().into(), 2), Row::Item(2), Row::Item(3)]);
        r.extend([Row::Header("Earlier".to_string().into(), 1), Row::Item(4)]);
        assert_eq!(super::group_span(&r, "Today"), Some((0, 1)));
        assert_eq!(super::group_span(&r, "Folded"), None);
        assert_eq!(super::group_span(&r, "Yesterday"), Some((2, 3)));
        assert_eq!(super::group_span(&r, "Earlier"), Some((4, 4)));
        assert_eq!(super::group_span(&r, "Missing"), None);
    }

    #[test]
    fn each_group_starts_a_row_and_a_row_spans_its_slices() {
        // 5 items then 2, three tiles a row, two slices a row
        let (units, first) = grid_units(&rows(&[("Today", 5), ("Earlier", 2)]), 3, 2);
        let tiles = |start, len, part| GridUnit::Tiles { start, len, part };
        assert_eq!(
            units,
            vec![
                GridUnit::Header("Today".into(), 5),
                tiles(0, 3, 0),
                tiles(0, 3, 1),
                tiles(3, 2, 0),
                tiles(3, 2, 1),
                GridUnit::Header("Earlier".into(), 2),
                tiles(5, 2, 0),
                tiles(5, 2, 1),
            ]
        );
        assert_eq!(first, [1, 1, 1, 3, 3, 6, 6], "each item's row starts at its first slice");
    }

    #[test]
    fn a_folded_group_keeps_its_header_alone() {
        let mut r = rows(&[("A", 2)]);
        r.push(Row::Header("Folded".to_string().into(), 4));
        let (units, first) = grid_units(&r, 4, 3);
        assert_eq!(units.len(), 1 + 3 + 1);
        assert_eq!(units[4], GridUnit::Header("Folded".into(), 4));
        assert_eq!(first, [1, 1]);
    }
}

#[cfg(test)]
mod recent_time_width_tests {
    use super::recent_time_width;

    #[test]
    fn keeps_stock_minimum_for_short_or_empty_timestamps() {
        assert_eq!(recent_time_width(0.), 130.);
        assert_eq!(recent_time_width(95.4), 130.);
        assert_eq!(recent_time_width(126.), 130.);
        assert_eq!(recent_time_width(f32::NAN), 130.);
    }

    #[test]
    fn grows_for_wider_locale_timestamps_with_rounding_margin() {
        assert_eq!(recent_time_width(126.1), 131.);
        assert_eq!(recent_time_width(148.2), 153.);
        assert_eq!(recent_time_width(195.0), 199.);
    }

    #[test]
    fn caps_extreme_timestamps() {
        assert_eq!(recent_time_width(256.0), 260.);
        assert_eq!(recent_time_width(400.0), 260.);
    }
}

#[cfg(test)]
mod autoscroll_tests {
    #[test]
    fn the_list_stands_still_near_the_spot_and_runs_faster_farther_away() {
        assert_eq!(super::autoscroll_speed(0.), 0.);
        assert_eq!(super::autoscroll_speed(10.), 0.);
        assert_eq!(super::autoscroll_speed(-10.), 0.);
        assert_eq!(super::autoscroll_speed(15.), 0., "the edge of the circle");
        let (near, far) = (super::autoscroll_speed(40.), super::autoscroll_speed(200.));
        assert!(near > 0. && far > near, "{near} {far}");
        assert_eq!(super::autoscroll_speed(-200.), -far, "above: the same speed upwards");
        // no ceiling: the window's edge has to fly, as it does in a browser
        assert!(super::autoscroll_speed(5000.) > super::autoscroll_speed(500.) * 10.);
    }

    /// 2026-12-07: the wheel click's scroll was not smooth - it stepped on a timer instead of a frame. A frame's step is the same
    /// number of pixels a second at any refresh rate, and a late frame is still one step of that speed, not a jump.
    #[test]
    fn the_auto_scroll_keeps_its_speed_whatever_the_frame_rate() {
        use std::time::Duration;
        let speed = |dt: Duration| super::autoscroll_frame_step(200., dt) / dt.as_secs_f32();
        let (at_60, at_144) = (speed(Duration::from_secs_f32(1. / 60.)), speed(Duration::from_secs_f32(1. / 144.)));
        assert!((at_60 - at_144).abs() < 1., "{at_60} {at_144} pixels a second");
        // a frame that took half a second waits no longer than a 50 ms one
        assert_eq!(super::autoscroll_frame_step(200., Duration::from_millis(50)), super::autoscroll_frame_step(200., Duration::from_millis(500)));
    }

    #[test]
    fn downloads_are_kept_only_on_their_own_page() {
        use std::path::PathBuf;
        assert!(super::downloads_kept(&super::Location::Downloads));
        assert!(!super::downloads_kept(&super::Location::DiskUsage(PathBuf::from("C:\\"))));
        assert!(!super::downloads_kept(&super::Location::Home));
        assert!(!super::downloads_kept(&super::Location::Path(PathBuf::from("C:\\"))));
    }

    /// Discord, 2026-12-04: a drag near the list's top or bottom edge scrolls it, faster nearer the edge; the middle stays still.
    #[test]
    fn a_drag_near_an_edge_scrolls_the_list_and_the_middle_does_not() {
        let h = 600.;
        assert_eq!(super::drag_edge_speed(300., h), 0., "the middle");
        assert!(super::drag_edge_speed(2., h) < 0., "the top edge scrolls up");
        assert!(super::drag_edge_speed(598., h) > 0., "the bottom edge scrolls down");
        assert!(super::drag_edge_speed(2., h).abs() > super::drag_edge_speed(40., h).abs(), "faster nearer the edge");
        assert_eq!(super::drag_edge_speed(60., h), 0., "outside the band");
        // a short list keeps a middle that takes a drop
        assert_eq!(super::drag_edge_speed(50., 100.), 0.);
    }
}

#[cfg(test)]
mod date_group_tests {
    use chrono::TimeZone;

    fn at(y: i32, m: u32, d: u32) -> chrono::DateTime<chrono::Local> {
        chrono::Local.with_ymd_and_hms(y, m, d, 12, 0, 0).single().unwrap()
    }

    /// Discussion 1095: the future, last week, last month and last year have groups of their own, in time order.
    #[test]
    fn dates_fall_into_their_groups_newest_first() {
        // Saturday 5 December 2026
        let now = at(2026, 12, 5);
        let group = |t: chrono::DateTime<chrono::Local>| super::relative_day(t.timestamp_millis(), now).1;
        assert_eq!(group(at(2026, 12, 9)), "Gelecekte");
        assert_eq!(group(at(2026, 12, 5)), "Bugün");
        assert_eq!(group(at(2026, 12, 4)), "Dün");
        assert_eq!(group(at(2026, 12, 1)), "Bu hafta", "Tuesday of the same week");
        assert_eq!(group(at(2026, 11, 26)), "Geçen hafta");
        assert_eq!(group(at(2026, 11, 20)), "Geçen ay");
        assert_eq!(group(at(2026, 6, 1)), "Bu yıl");
        assert_eq!(group(at(2025, 3, 1)), "Geçen yıl");
        assert_eq!(group(at(2020, 3, 1)), "Daha eski");
        // before 1970 is a real date (issue 2615), not unknown; 0 still is
        assert_eq!(group(at(1965, 6, 15)), "Daha eski");
        assert_eq!(super::relative_day(0, now).1, "Bilinmiyor");
        // a January: last month is December of the year before
        assert_eq!(super::relative_day(at(2026, 12, 20).timestamp_millis(), at(2027, 1, 20)).1, "Geçen ay");
        let order: Vec<u32> = [at(2026, 12, 9), at(2026, 12, 5), at(2026, 12, 4), at(2026, 12, 1), at(2026, 11, 26), at(2026, 11, 20), at(2026, 6, 1), at(2025, 3, 1), at(2020, 3, 1)]
            .iter()
            .map(|t| super::relative_day(t.timestamp_millis(), now).0)
            .collect();
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    }
}

/// Where "Open file location" shows its folder.
#[derive(Debug, PartialEq, Eq)]
enum LocationWay {
    Here,
    NewTab,
    NewWindow,
}

/// Shift wins over Ctrl: a window is the bigger request.
fn location_way(ctrl: bool, shift: bool) -> LocationWay {
    if shift {
        LocationWay::NewWindow
    } else if ctrl {
        LocationWay::NewTab
    } else {
        LocationWay::Here
    }
}

#[cfg(windows)]
use windows::Win32::UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_CONTROL, VK_SHIFT};

/// Whether a key is held now (the hardware's state, not the window's queue: a menu's click comes after its own window).
#[cfg(windows)]
fn key_held(vk: VIRTUAL_KEY) -> bool {
    (unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(vk.0 as i32) } as u16 & 0x8000) != 0
}

#[cfg(not(windows))]
const VK_CONTROL: u16 = 0;
#[cfg(not(windows))]
const VK_SHIFT: u16 = 0;
#[cfg(not(windows))]
fn key_held(_vk: u16) -> bool {
    false
}

#[cfg(test)]
mod location_way_tests {
    use super::{LocationWay, location_way};

    #[test]
    fn ctrl_opens_a_new_tab_shift_a_new_window_and_nothing_here() {
        assert_eq!(location_way(false, false), LocationWay::Here);
        assert_eq!(location_way(true, false), LocationWay::NewTab);
        assert_eq!(location_way(false, true), LocationWay::NewWindow);
        assert_eq!(location_way(true, true), LocationWay::NewWindow, "Shift wins");
    }
}

#[cfg(test)]
mod recent_filter_tests {
    use super::{RecentSize, RecentWhen};

    #[test]
    fn the_created_filter_keeps_the_window_and_unknown_stamps() {
        let now = 1_000_000_000_000;
        assert!(RecentWhen::Any.keeps(Some(0), now));
        assert!(RecentWhen::Day.keeps(None, now), "no stamp: kept");
        assert!(RecentWhen::Day.keeps(Some(now - 3_600_000), now));
        assert!(!RecentWhen::Day.keeps(Some(now - 25 * 3_600_000), now));
        assert!(RecentWhen::Week.keeps(Some(now - 6 * 86_400_000), now));
        assert!(!RecentWhen::Week.keeps(Some(now - 8 * 86_400_000), now));
        assert!(RecentWhen::Month.keeps(Some(now - 29 * 86_400_000), now));
        assert!(!RecentWhen::Month.keeps(Some(now - 31 * 86_400_000), now));
    }

    #[test]
    fn the_size_filter_buckets_files_and_keeps_folders_and_unknown_sizes() {
        let mb = RecentSize::MB;
        assert!(RecentSize::Any.keeps(Some(10), false));
        assert!(RecentSize::Small.keeps(Some(mb - 1), false));
        assert!(!RecentSize::Small.keeps(Some(mb), false));
        assert!(RecentSize::Medium.keeps(Some(mb), false));
        assert!(RecentSize::Medium.keeps(Some(10 * mb), false));
        assert!(!RecentSize::Medium.keeps(Some(101 * mb), false));
        assert!(RecentSize::Large.keeps(Some(101 * mb), false));
        assert!(RecentSize::Small.keeps(Some(10 * mb), true), "a folder has no size to judge");
        assert!(RecentSize::Small.keeps(None, false), "unknown: kept");
    }
}

#[cfg(test)]
mod drive_title_tests {
    use super::same_root;
    use std::path::Path;

    /// Issue 1432: a tab at a drive's root takes the drive's name; only the root itself, not a folder on it.
    #[test]
    fn only_a_drive_root_is_named_after_its_drive() {
        assert!(same_root(Path::new(r"D:\"), Path::new(r"D:\")));
        assert!(same_root(Path::new(r"D:\"), Path::new("d:")));
        assert!(!same_root(Path::new(r"D:\"), Path::new(r"D:\Backup")));
        assert!(!same_root(Path::new(r"D:\"), Path::new(r"E:\")));
    }
}

#[cfg(test)]
mod a11y_description_tests {
    use super::join_description;

    #[test]
    fn leaves_out_what_is_missing_or_empty() {
        let d = join_description(&[Some("JPEG image".into()), Some("2 MB".into()), Some(String::new())]);
        assert_eq!(d, "JPEG image, 2 MB");
        // a folder whose size is not measured says nothing of size
        let d = join_description(&[Some("File folder".into()), None, Some("1/2/2026".into())]);
        assert_eq!(d, "File folder, 1/2/2026");
        assert_eq!(join_description(&[None, Some(String::new())]), "");
    }
}

#[cfg(test)]
mod heatmap_tests {
    use super::{heat_badge, heat_color, heat_fill};

    /// The heatmap follows One Commander's badges as measured: red now, yellow at a day, green by three weeks, turquoise at a
    /// month, blue at six months, lilac at a year and paler after; the same strength of tint for every age, none for an unknown
    /// date.
    #[test]
    fn the_colours_follow_one_commanders_badges() {
        let day = 1440.;
        let hue = |m: f32| heat_color(m).0;
        let near = |a: f32, b: f32| (a - b).abs() < 0.5;
        assert!(near(hue(0.), 0.));
        assert!(near(hue(day), 52.));
        assert!(near(hue(3. * day), 70.));
        assert!(near(hue(20. * day), 162.));
        assert!(near(hue(180. * day), 225.));
        assert!(near(hue(365. * day), 254.));
        assert!(near(hue(50. * 365. * day), 275.));
        // two days and three weeks are told apart (the first scale had them 18° apart)
        assert!(hue(20. * day) - hue(2. * day) > 80.);
        // older is always further along, and from a year on paler
        let ages = [1., 5., 30., 100., 300., 600., day, 1.5 * day, 5. * day, 60. * day, 300. * day, 3. * 365. * day, 8. * 365. * day];
        assert!(ages.windows(2).all(|w| hue(w[0]) < hue(w[1])));
        assert!(heat_color(3. * 365. * day).1 < heat_color(180. * day).1);
        let now = 1_800_000_000_000;
        let (fresh, old) = (heat_fill(now - 60_000, now, false).unwrap(), heat_fill(now - 400 * 24 * 3_600_000, now, false).unwrap());
        assert_eq!(fresh.a, old.a);
        assert_eq!(heat_fill(0, now, false), None);
        assert_eq!(heat_badge(0, now, false, false), None);
        // the badge keeps its hue in every theme; it is opaque but on glass, where it has an edge
        let day_old = now - 24 * 3_600_000;
        let (light, dark, glass) = (heat_badge(day_old, now, false, false).unwrap(), heat_badge(day_old, now, true, false).unwrap(), heat_badge(day_old, now, true, true).unwrap());
        assert_eq!((light.fill.h, light.fill.a, light.edge), (dark.fill.h, 1., None));
        assert!(dark.fill.l < 0.5 && light.fill.l > 0.7 && dark.text.l > light.text.l);
        assert!(glass.fill.a < 1. && glass.edge.is_some());
        // a date in the future (a clock that was ahead) counts as just now
        assert_eq!(heat_fill(now + 3_600_000, now, true).map(|c| c.h), heat_fill(now, now, true).map(|c| c.h));
    }
}

#[cfg(test)]
mod recent_sort_tests {
    use super::{RecentSort, sort_recent};
    use crate::places::Recent;
    use std::path::PathBuf;

    fn r(name: &str, size: Option<u64>) -> Recent {
        Recent { name: name.into(), target: PathBuf::from(name), used_ms: 0, is_dir: size.is_none(), size, created_ms: None }
    }

    #[test]
    fn the_size_orders_put_the_folders_with_the_smallest_files() {
        let mut v = vec![r("big", Some(100)), r("folder", None), r("small", Some(1))];
        sort_recent(&mut v, RecentSort::SizeAsc);
        assert_eq!(v.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["folder", "small", "big"]);
        sort_recent(&mut v, RecentSort::SizeDesc);
        assert_eq!(v.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["big", "small", "folder"]);
    }

    #[test]
    fn the_feeds_own_order_is_left_alone() {
        let mut v = vec![r("b", Some(5)), r("a", Some(1))];
        sort_recent(&mut v, RecentSort::Opened);
        assert_eq!(v.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["b", "a"]);
    }
}
#[cfg(test)]
mod remote_open_dir_tests {
    use super::remote_open_dir;
    use std::path::Path;

    #[test]
    fn two_folders_of_a_server_keep_their_opened_files_apart() {
        let a = remote_open_dir(Path::new("sftp://me@h/srv/a/notes.txt"));
        assert_eq!(a, remote_open_dir(Path::new("sftp://me@h/srv/a/other.txt")), "one folder, one place");
        assert_ne!(a, remote_open_dir(Path::new("sftp://me@h/srv/b/notes.txt")), "another folder");
        assert_ne!(a, remote_open_dir(Path::new("sftp://me@other/srv/a/notes.txt")), "another server");
        assert_ne!(remote_open_dir(Path::new("sftp://me@h/x.txt")), remote_open_dir(Path::new("sftp://me@g/x.txt")), "two servers' roots");
        assert!(a.starts_with(std::env::temp_dir().join("rustyfiles-ftp")));
        let ftp = remote_open_dir(Path::new("ftp://user:secret@h/a/notes.txt"));
        assert!(!ftp.to_string_lossy().contains("secret"), "a password in the address is not written out");
    }
}
#[cfg(test)]
mod grid_rename_tests {
    use super::{archive_destination, grid_rename_max_rows_for, strip_rename_newlines};

    #[test]
    fn grid_rename_grows_to_at_least_three_lines_or_tile_setting() {
        assert_eq!(grid_rename_max_rows_for(0), 3);
        assert_eq!(grid_rename_max_rows_for(1), 3);
        assert_eq!(grid_rename_max_rows_for(2), 4);
    }

    #[test]
    fn strip_rename_newlines_removes_cr_and_lf() {
        assert_eq!(strip_rename_newlines("hello\nworld"), "helloworld");
        assert_eq!(strip_rename_newlines("a\r\nb\nc\r"), "abc");
        assert_eq!(strip_rename_newlines("plain.txt"), "plain.txt");
    }

    #[test]
    fn archives_follow_the_setting_and_folders_stay_here() {
        use crate::settings::ArchiveOpen as A;
        for choice in [A::Here, A::NewTab, A::NewWindow, A::OtherPane] {
            assert_eq!(archive_destination(choice, false), choice);
            assert_eq!(archive_destination(choice, true), A::Here);
        }
    }
}

/// Timing of the 100,000-entry paths of the list (perf review 2026-12-16). Machine-dependent, so they are ignored by default and
/// only print: run one alone with `cargo test -p rf-app --lib view_cost -- --ignored --nocapture`.
#[cfg(test)]
mod view_cost_tests {
    // (no `use super::*`: it brings gpui's own `test` attribute in and `#[test]` then recurses)
    use super::{Entry, Filter, GroupBy, Instant, SortKey, SortSpec, SortThen, a11y_item_description, compute_view, sort_click_off_thread, sort_reads_size, sorts_off_thread, view_from_sorted};
    use rf_core::EntryKind;

    fn big(n: usize) -> Vec<Entry> {
        let now = 1_800_000_000_000i64;
        (0..n)
            .map(|i| {
                let name = match i % 5 {
                    0 => format!("Rapor Şubat {i}.PDF"),
                    1 => format!("IMG_{i:06}.JPG"),
                    2 => format!("notes-{}-{i}.txt", i * 7 % 997),
                    3 => format!("Çalışma_{i}.docx"),
                    _ => format!("Photo {i}.png"),
                };
                let kind = if i % 400 == 0 { EntryKind::Dir } else { EntryKind::File };
                Entry::new(&name, kind, (i as u64 * 2654435761) % 5_000_000, now - ((i as i64 * 40_503_977) % (5 * 365 * 86_400_000)), now - (i as i64 * 1_000_003 % 900_000_000), 0)
            })
            .collect()
    }

    /// What a view shows, as one number: the visible order and the headers with their counts.
    fn fingerprint(v: &super::View) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        v.visible.hash(&mut h);
        v.row_of_vi.hash(&mut h);
        for r in &v.rows {
            match r {
                super::Row::Header(l, n) => (l.as_ref(), n).hash(&mut h),
                super::Row::Item(i) => i.hash(&mut h),
            }
        }
        h.finish()
    }

    fn time<R>(what: &str, f: impl FnOnce() -> R) -> R {
        let t = Instant::now();
        let r = f();
        println!("{what}: {:?}", t.elapsed());
        r
    }

    #[test]
    #[ignore]
    fn view_cost_sorts_and_groupings() {
        let es = big(100_000);
        let f = Filter { show_hidden: true, show_system: true, ..Filter::default() };
        for key in [SortKey::Name, SortKey::Size, SortKey::Modified] {
            let spec = SortSpec { key, ..SortSpec::default() };
            time(&format!("sort {key:?}"), || compute_view(&es, &f, spec, SortThen::NONE, GroupBy::None, None));
        }
        // what a screen reader's description costs a row, which a frame of 40 rows paid whether or not one was connected
        time("a11y description of 40,000 rows", || es.iter().take(40_000).map(|e| a11y_item_description(e, None).len()).sum::<usize>());
        // what the click handler still pays on the interface thread when the sort runs in the background
        time("clone of the entries", || es.clone());
        let spec = SortSpec::default();
        let sorted = compute_view(&es, &f, spec, SortThen::NONE, GroupBy::None, None).sorted;
        for g in [GroupBy::Modified, GroupBy::Created, GroupBy::Day, GroupBy::Month, GroupBy::Year, GroupBy::Type, GroupBy::Size, GroupBy::Name] {
            let v = time(&format!("group {g:?}"), || view_from_sorted(&es, sorted.clone(), &f, spec, SortThen::NONE, g, None));
            println!("   rows {} fingerprint {}", v.rows.len(), fingerprint(&v));
        }
        for q in ["ş", "rapor", "çalış", "IMG_00"] {
            let fq = Filter { query: q.into(), ..f.clone() };
            let v = time(&format!("filter {q:?}"), || view_from_sorted(&es, sorted.clone(), &fq, spec, SortThen::NONE, GroupBy::None, None));
            println!("   kept {}", v.visible.len());
        }
    }

    #[test]
    fn only_big_folders_sort_off_the_thread_and_only_when_the_entries_alone_decide_the_order() {
        let by = |key| SortSpec { key, ..SortSpec::default() };
        assert!(!sorts_off_thread(19_999, GroupBy::None, by(SortKey::Name)));
        assert!(sorts_off_thread(20_000, GroupBy::None, by(SortKey::Name)));
        assert!(sorts_off_thread(100_000, GroupBy::Modified, by(SortKey::Size)));
        // a grouping that asks the tag store or the parents, and the sorts by rank, are made where that state is
        assert!(!sorts_off_thread(100_000, GroupBy::Tag, by(SortKey::Name)));
        assert!(!sorts_off_thread(100_000, GroupBy::Folder, by(SortKey::Name)));
        assert!(!sorts_off_thread(100_000, GroupBy::None, by(SortKey::Tag)));
        // while the listing streams in the sort is made once, on this thread (the background one could never be installed)
        assert!(sort_click_off_thread(false, 100_000, GroupBy::None, by(SortKey::Name)));
        assert!(!sort_click_off_thread(true, 100_000, GroupBy::None, by(SortKey::Name)));
    }

    #[test]
    fn a_sort_that_reads_sizes_is_the_one_a_measured_folder_size_spoils() {
        let by = |key| SortSpec { key, ..SortSpec::default() };
        assert!(!sort_reads_size(by(SortKey::Name), SortThen::NONE, GroupBy::Modified));
        assert!(sort_reads_size(by(SortKey::Size), SortThen::NONE, GroupBy::None));
        assert!(sort_reads_size(by(SortKey::Name), SortThen::NONE, GroupBy::Size));
        let then = SortThen::from_list(SortKey::Name, &[(SortKey::Size, rf_core::SortDir::Asc)]);
        assert!(sort_reads_size(by(SortKey::Name), then, GroupBy::None));
    }

    /// The headers of a grouped view, in order, with how many items each holds.
    fn headers(v: &super::View) -> Vec<(String, usize)> {
        v.rows.iter().filter_map(|r| if let super::Row::Header(l, n) = r { Some((l.to_string(), *n)) } else { None }).collect()
    }

    #[test]
    fn grouping_by_size_orders_the_groups_and_keeps_the_sort_inside_each() {
        let f = Filter { show_hidden: true, show_system: true, ..Filter::default() };
        let es = vec![
            Entry::new("big.bin", EntryKind::File, 5_000_000, 1, 0, 0),
            Entry::new("a-dir", EntryKind::Dir, 0, 1, 0, 0),
            Entry::new("empty.txt", EntryKind::File, 0, 1, 0, 0),
            Entry::new("big2.bin", EntryKind::File, 6_000_000, 1, 0, 0),
            Entry::new("tiny.txt", EntryKind::File, 10, 1, 0, 0),
        ];
        let v = compute_view(&es, &f, SortSpec::default(), SortThen::NONE, GroupBy::Size, None);
        assert_eq!(headers(&v), [("Klasörler".into(), 1), ("Boş".into(), 1), ("Çok küçük (< 16 KB)".into(), 1), ("Orta (≤ 128 MB)".into(), 2)]);
        let names: Vec<&str> = v.visible.iter().map(|&i| &*es[i as usize].name).collect();
        assert_eq!(names, ["a-dir", "empty.txt", "tiny.txt", "big.bin", "big2.bin"]);
        // every item row points at its place in the visible list, after its header
        assert_eq!(v.row_of_vi, [1, 3, 5, 7, 8]);
    }

    #[test]
    fn grouping_by_year_puts_the_newest_first_and_unknown_dates_last() {
        let f = Filter { show_hidden: true, show_system: true, ..Filter::default() };
        let ms = |y: i32| chrono::TimeZone::with_ymd_and_hms(&chrono::Local, y, 6, 15, 12, 0, 0).unwrap().timestamp_millis();
        let es = vec![
            Entry::new("old.txt", EntryKind::File, 1, ms(2019), 0, 0),
            Entry::new("none.txt", EntryKind::File, 1, 0, 0, 0),
            Entry::new("new.txt", EntryKind::File, 1, ms(2024), 0, 0),
            Entry::new("new2.txt", EntryKind::File, 1, ms(2024), 0, 0),
        ];
        let v = compute_view(&es, &f, SortSpec::default(), SortThen::NONE, GroupBy::Year, None);
        assert_eq!(headers(&v), [("2024".into(), 2), ("2019".into(), 1), ("Bilinmiyor".into(), 1)]);
    }

    /// The patch as it was made before `patch_entries` took the allocations out (kept to compare with, and to time).
    fn patch_before(old: &[Entry], found: &[(String, Option<Entry>)], old_ranks: Option<&[u32]>) -> (Vec<Entry>, Vec<u32>, usize, std::collections::HashMap<String, u32>) {
        use std::collections::{HashMap, HashSet};
        fn fold(s: &str) -> std::borrow::Cow<'_, str> {
            if s.bytes().all(|b| b.is_ascii() && !b.is_ascii_uppercase()) { s.into() } else { s.to_lowercase().into() }
        }
        let mut gone: HashSet<String> = found.iter().map(|(n, _)| fold(n).into_owned()).collect();
        gone.extend(found.iter().filter_map(|(_, e)| e.as_ref()).map(|e| fold(&e.name).into_owned()));
        let mut gone_ranks: HashMap<String, u32> = HashMap::new();
        let mut remap = vec![u32::MAX; old.len()];
        let mut fresh = Vec::with_capacity(old.len() + found.len());
        for (i, e) in old.iter().enumerate() {
            if gone.contains(fold(&e.name).as_ref()) {
                if let Some(r) = old_ranks {
                    gone_ranks.insert(fold(&e.name).into_owned(), r[i]);
                }
                continue;
            }
            remap[i] = fresh.len() as u32;
            fresh.push(e.clone());
        }
        let kept = fresh.len();
        let mut added = HashSet::new();
        for e in found.iter().filter_map(|(_, e)| e.clone()) {
            if added.insert(e.name.clone()) {
                fresh.push(e);
            }
        }
        (fresh, remap, kept, gone_ranks)
    }

    fn file(name: &str) -> Entry {
        Entry::new(name, EntryKind::File, 1, 1, 0, 0)
    }

    #[test]
    fn a_patch_keeps_the_rest_in_order_and_follows_names_without_case() {
        let old: Vec<Entry> = ["a.txt", "B.TXT", "İşlem.doc", "ΟΔΥΣΣΕΑΣ.txt", "keep.me", "gone.txt"].iter().map(|n| file(n)).collect();
        let ranks: Vec<u32> = (10..16).collect();
        let found = vec![
            // a rename that only changes case reports the old spelling
            ("A.TXT".to_string(), Some(file("A.txt"))),
            ("b.txt".to_string(), None),
            ("i̇şlem.doc".to_string(), Some(file("İşlem.doc"))),
            ("οδυσσεασ.txt".to_string(), Some(file("οδυσσεας.txt"))),
            ("gone.txt".to_string(), None),
            // the Kelvin sign folds to an ASCII k
            ("\u{212A}eep.me".to_string(), None),
            ("new.txt".to_string(), Some(file("new.txt"))),
            ("new.txt".to_string(), Some(file("new.txt"))),
        ];
        let p = super::patch_entries(&old, found.clone(), Some(&ranks));
        let (fresh, remap, kept, gone_ranks) = patch_before(&old, &found, Some(&ranks));
        let names = |v: &[Entry]| v.iter().map(|e| e.name.to_string()).collect::<Vec<_>>();
        assert_eq!(names(&p.fresh), names(&fresh));
        assert_eq!((p.remap.clone(), p.kept, p.gone_ranks.clone()), (remap, kept, gone_ranks));
        assert_eq!(names(&p.fresh)[..p.kept], [] as [&str; 0]);
        assert_eq!(p.remap, [u32::MAX; 6]);
        assert_eq!(p.gone_ranks.get("a.txt"), Some(&10));
        assert_eq!(p.fresh.len(), 4, "A.txt, İşlem.doc, οδυσσεας.txt and new.txt once");
        // with more changed names than a few the lookup is a hash set: the same result
        let many: Vec<(String, Option<Entry>)> = (0..20).map(|i| (format!("x{i}.dat"), None)).chain(found.clone()).collect();
        let q = super::patch_entries(&old, many.clone(), Some(&ranks));
        let (fresh, remap, kept, gone_ranks) = patch_before(&old, &many, Some(&ranks));
        assert_eq!((names(&q.fresh), q.remap, q.kept, q.gone_ranks), (names(&fresh), remap, kept, gone_ranks));
    }

    #[test]
    #[ignore]
    fn view_cost_a_patch_of_100000_entries() {
        let es = big(100_000);
        let found = vec![("IMG_000001.JPG".to_string(), Some(file("IMG_000001.JPG"))), ("Photo 4.png".to_string(), None)];
        time("clone loop alone", || es.iter().cloned().collect::<Vec<_>>());
        for _ in 0..3 {
            time("patch before", || patch_before(&es, &found, None));
            time("patch after", || super::patch_entries(&es, found.clone(), None));
        }
        let before = patch_before(&es, &found, None);
        let after = super::patch_entries(&es, found.clone(), None);
        assert_eq!(before.2, after.kept);
        assert_eq!(before.1, after.remap);
    }
}

#[cfg(test)]
mod library_file_tests {
    // (no `use super::*`: it brings gpui's own `test` attribute in and `#[test]` then recurses)
    use super::is_library_file;
    use std::path::Path;

    /// Issue 3280: a library file opens as the library, whatever the case of its name; other files do not.
    #[test]
    fn a_library_file_is_known_by_its_extension() {
        assert!(is_library_file(Path::new(r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Libraries\Documents.library-ms")));
        assert!(is_library_file(Path::new("Pictures.LIBRARY-MS")));
        assert!(!is_library_file(Path::new("Documents.library-ms.txt")));
        assert!(!is_library_file(Path::new("library-ms")));
    }
}

#[cfg(test)]
mod rtl_lines_tests {
    // (no `use super::*`: it brings gpui's own `test` attribute in and `#[test]` then recurses)
    use super::rtl_lines;
    use gpui_kit::px;

    /// Issue 3315: a right-to-left name takes as many lines as the grid gives a name, not two whatever the setting says.
    #[test]
    fn a_right_to_left_name_uses_every_line_the_grid_gives() {
        // every character 10 px wide, a tile 100 px wide: ten characters a line
        let width = |s: &str| px(10. * s.chars().count() as f32);
        let name = "اب جد هوز حطي كلمن سعفص قرشت ثخذ ضظغ";
        let two = rtl_lines(name, px(100.), 2, &width);
        assert_eq!(two.len(), 2, "{two:?}");
        assert_eq!(two[0], "اب جد هوز");
        assert!(two[1].contains('…'), "what is left does not fit the second line: {two:?}");
        let four = rtl_lines(name, px(100.), 4, &width);
        assert_eq!(four, ["اب جد هوز", "حطي كلمن", "سعفص قرشت", "ثخذ ضظغ"]);
        assert!(four.iter().all(|l| width(l) <= px(100.)));
        // a name that fits is one line, and so is one with no space to split at (cut)
        assert_eq!(rtl_lines("اب جد", px(100.), 4, &width), ["اب جد"]);
        let unbroken = rtl_lines("ابجدهوزحطيكلمنسعفص", px(100.), 4, &width);
        assert_eq!(unbroken.len(), 1);
        assert!(unbroken[0].contains('…'));
        // a word wider than the tile in the middle ends the splitting there: it and the rest are the last line
        let stuck = rtl_lines("اب ابجدهوزحطيكلمنسعفص جد", px(100.), 4, &width);
        assert_eq!(stuck.len(), 2, "{stuck:?}");
        assert_eq!(stuck[0], "اب");
    }

    /// Issue 3462: the hover card gives a long right-to-left name three lines, in reading order, the
    /// beginning of the name on the first row (GPUI's own wrapping put the end there).
    #[test]
    fn a_hover_card_name_keeps_its_lines_in_reading_order() {
        let width = |s: &str| px(10. * s.chars().count() as f32);
        let name = "اب جد هوز حطي كلمن سعفص قرشت";
        assert_eq!(rtl_lines(name, px(100.), 3, &width), ["اب جد هوز", "حطي كلمن", "سعفص قرشت"]);
    }
}

#[cfg(test)]
mod refresh_keeps_place_tests {
    // (no `use super::*`: it brings gpui's own `test` attribute in and `#[test]` then recurses)
    use super::{refresh_keeps_place, reread_is_hard};
    use rf_core::Location;
    use std::path::PathBuf;

    /// Issue 3908: F5 in a plain folder keeps the selection, the cursor and the scroll place. The other
    /// pages, a listing under way and a place showing an error keep the hard load.
    #[test]
    fn only_a_plain_folder_keeps_its_place_on_refresh() {
        let folder = Location::Path(PathBuf::from(r"C:\Users\x\Documents"));
        assert!(refresh_keeps_place(&folder, false, false));
        assert!(!refresh_keeps_place(&folder, true, false));
        assert!(!refresh_keeps_place(&folder, false, true));
        assert!(!refresh_keeps_place(&Location::Home, false, false));
        assert!(!refresh_keeps_place(&Location::RecycleBin, false, false));
    }

    /// Issue 3412: a server's folder is read again softly after an upload, so the selection stays, unless it shows an error, which
    /// only the hard load takes away. Folders on this PC are read again as before.
    #[test]
    fn only_a_servers_error_makes_the_reread_after_a_transfer_a_hard_one() {
        for server in ["ftp://h:2121/in", r"sftp://me@h\srv"] {
            let server = Location::Path(PathBuf::from(server));
            assert!(!reread_is_hard(&server, false));
            assert!(reread_is_hard(&server, true));
        }
        assert!(!reread_is_hard(&Location::Path(PathBuf::from(r"\\nas\share")), true));
        assert!(!reread_is_hard(&Location::Home, true));
    }
}

#[cfg(test)]
mod column_scroll_tests {
    // (no `use super::*`: it brings gpui's own `test` attribute in and `#[test]` then recurses)
    use super::restrict_column_scroll;
    use gpui_kit::{Styled, div, uniform_list};

    /// Issue 4914: a column list inside the horizontal Columns strip must stay on its vertical
    /// axis so sideways wheel / touchpad scrolling moves only the strip.
    #[test]
    fn column_lists_restrict_scrolling_to_their_vertical_axis() {
        let mut list = restrict_column_scroll(uniform_list("col-test", 10, |range, _, _| {
            range.map(|_| div()).collect::<Vec<_>>()
        }));
        assert_eq!(list.style().restrict_scroll_to_axis, Some(true));
    }
}
