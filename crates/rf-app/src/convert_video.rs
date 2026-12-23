//! Video conversions on the file manager's side: the right-click "Dönüştür" entries for videos, the Shift+click options, and the
//! start of a helper process per file (`convert_video_helper`, which does the work with Windows' Media Foundation). One file after
//! another (an encoder fills the PC by itself), progress by time inside the file, a stop kills the helper and removes the half file.
//!
//! The new file is made empty here first (`rf_convert::video::reserve_new`: a name that is taken gets a number, a file is never
//! replaced) and the helper fills it; it is removed again when the helper fails, crashes, hangs or is stopped.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use gpui_kit::gpui::{App, SharedString, Window};
use gpui_kit::assets::IconName as L;
use rf_convert::video::{self, VideoJob, VideoOptions, VideoQuality, VideoTarget};

use crate::fluent_menu::{Item, MenuIcon};
use crate::t;

/// A helper that says nothing for this long is stuck (a driver that hangs) and is ended. Progress comes with every few pictures, so a
/// healthy encoder never stays quiet near this long.
const SILENCE: Duration = Duration::from_secs(180);

/// A conversion that was stopped by the user (not a failure).
#[derive(Debug)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled")
    }
}

impl std::error::Error for Cancelled {}

/// What the helper's output says.
#[derive(Debug, PartialEq)]
enum Line {
    Progress(u32),
    Note(String),
    Done,
    Failed(String),
}

fn parse_line(line: &str) -> Option<Line> {
    let line = line.trim_end();
    if line == "OK" {
        return Some(Line::Done);
    }
    let (kind, rest) = line.split_once(' ')?;
    match kind {
        "P" => Some(Line::Progress(rest.trim().parse::<u32>().ok()?.min(1000))),
        "N" => Some(Line::Note(rest.to_string())),
        "E" => Some(Line::Failed(rest.to_string())),
        _ => None,
    }
}

/// Converts one video: `source` into `target`, next to it. `progress(permille)` is told how far the file is. Gives the new file.
/// `cancel` set stops it at once (the helper is ended and the half file removed; the error is [`Cancelled`]).
pub fn convert_one(source: &Path, target: VideoTarget, options: &VideoOptions, cancel: &AtomicBool, progress: &dyn Fn(u32)) -> anyhow::Result<PathBuf> {
    if target.is_prores() {
        return crate::convert_ffmpeg::convert_prores(source, target, options, cancel, progress);
    }
    let dir = source.parent().ok_or_else(|| anyhow::anyhow!("{} has no folder", source.display()))?;
    let dest = rf_convert::video::reserve_new(dir, &rf_convert::target_name(source, target.ext()))?;
    let result = run_helper(&VideoJob { source: source.to_path_buf(), dest: dest.clone(), target, options: *options }, cancel, progress);
    match result {
        Ok(()) => Ok(dest),
        Err(e) => {
            // (the half file is never left: the name was ours, so removing it takes nobody's file)
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

fn run_helper(job: &VideoJob, cancel: &AtomicBool, progress: &dyn Fn(u32)) -> anyhow::Result<()> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg(crate::convert_video_helper::ARG)
        .args(job.to_args())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| anyhow::anyhow!("no pipe to the converter"))?;
    let (tx, rx) = std::sync::mpsc::channel::<Line>();
    std::thread::Builder::new().name("rf-convert-video-reader".into()).spawn(move || {
        // ends with the helper: its output closes
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if let Some(l) = parse_line(&line) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        }
    })?;
    let mut last_heard = Instant::now();
    let outcome: anyhow::Result<()> = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(Cancelled.into());
        }
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(Line::Progress(p)) => {
                last_heard = Instant::now();
                progress(p);
            }
            Ok(Line::Note(n)) => {
                last_heard = Instant::now();
                log::warn!("convert {}: {n}", job.source.display());
            }
            Ok(Line::Done) => break Ok(()),
            Ok(Line::Failed(why)) => break Err(anyhow::anyhow!("{why}")),
            Err(RecvTimeoutError::Timeout) => {
                if last_heard.elapsed() > SILENCE {
                    break Err(anyhow::anyhow!("{}", t!("Dönüştürücü yanıt vermedi ve sonlandırıldı")));
                }
            }
            // the output closed with no word of the end: the helper crashed (a driver, a decoder)
            Err(RecvTimeoutError::Disconnected) => break Err(anyhow::anyhow!("{}", t!("Dönüştürücü beklenmedik biçimde kapandı"))),
        }
    };
    if outcome.is_err() {
        let _ = child.kill();
    }
    let _ = child.wait();
    outcome
}

/// Converts `sources` one after another. `progress(permille of the whole, name of the file)`. A cancel ends the loop at once: the
/// files not begun are not among the outcomes.
pub fn convert_all(
    sources: &[PathBuf],
    target: VideoTarget,
    options: &VideoOptions,
    cancel: &AtomicBool,
    progress: &dyn Fn(u32, &str),
) -> Vec<(PathBuf, anyhow::Result<PathBuf>)> {
    let n = sources.len().max(1) as u32;
    let mut out = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let name = rf_core::history::display_name(source);
        let i = i as u32;
        progress(i * 1000 / n, &name);
        let r = if rf_convert::is_video(&rf_convert::ext_of(source)) {
            convert_one(source, target, options, cancel, &|p| progress((i * 1000 + p) / n, &name))
        } else {
            Err(anyhow::anyhow!("not a video the converter takes"))
        };
        let stopped = r.as_ref().err().is_some_and(|e| e.downcast_ref::<Cancelled>().is_some());
        if stopped {
            break;
        }
        out.push((source.clone(), r));
    }
    out
}


/// The targets of the "Dönüştür" menu for a selection; empty unless every item is a video (told by the names alone).
pub fn targets(items: &[PathBuf]) -> Vec<VideoTarget> {
    let exts: Vec<String> = items.iter().map(|p| rf_convert::ext_of(p)).collect();
    // (asked only when a video is there: the question starts a thread the first time)
    if !exts.is_empty() && exts.iter().all(|e| rf_convert::is_video(e)) {
        video::video_targets(exts.iter().map(String::as_str), rf_win::convert_video::encoders_cached())
    } else {
        Vec::new()
    }
}

/// The name of a target in the menu: the formats' own names, and the pictures and the sound said in the interface's language.
fn label(target: VideoTarget) -> String {
    match target {
        VideoTarget::FramePng => t!("PNG (bir kare)").to_string(),
        VideoTarget::FrameJpeg => t!("JPEG (bir kare)").to_string(),
        VideoTarget::Gif => t!("GIF (animasyon)").to_string(),
        other => other.label().to_string(),
    }
}

fn target_icon(target: VideoTarget) -> MenuIcon {
    MenuIcon::Lucide(match target {
        VideoTarget::Mp4H264
        | VideoTarget::Mp4Hevc
        | VideoTarget::Mp4Av1
        | VideoTarget::MovProresProxy
        | VideoTarget::MovProresLt
        | VideoTarget::MovProres422
        | VideoTarget::MovProresHq
        | VideoTarget::MovProres4444 => L::FileVideoCamera,
        VideoTarget::M4a | VideoTarget::Mp3 | VideoTarget::Wav => L::FileMusic,
        VideoTarget::Gif | VideoTarget::FramePng | VideoTarget::FrameJpeg => L::FileImage,
    })
}

/// The "Dönüştür" submenu of videos: one row a target. A click converts at the options a plain click uses; with Shift held the
/// options are asked first. When FFmpeg is available, also adds a `MOV (ProRes)` submenu (becomes a 2nd-level ring slice)
/// and, for 2+ selected videos, a "Juntar vídeos (MP4)" action.
pub fn menu(items: &[PathBuf], targets: &[VideoTarget]) -> Vec<Item> {
    let make_row = |target: VideoTarget| {
        let items = items.to_vec();
        Item::action(label(target), target_icon(target), move |window, cx| {
            if crate::ctx_menu::shift_down() {
                options_dialog(items.clone(), target, window, cx);
            } else {
                let options = crate::convert_defaults::rows(cx, &format!("video:{}", label(target)), 5)
                    .map(|v| options_from_rows(v[0], v[1], v[2], v[3], v[4]))
                    .unwrap_or_default();
                crate::status_center::convert_videos(cx, items.clone(), target, options);
            }
        })
    };
    let mut rows: Vec<Item> = targets.iter().copied().map(make_row).collect();
    if crate::convert_ffmpeg::available() {
        let prores_rows: Vec<Item> = VideoTarget::PRORES_ALL.into_iter().map(make_row).collect();
        rows.push(Item::sub("MOV (ProRes)", MenuIcon::Lucide(L::FileVideoCamera), prores_rows));
        if items.len() >= 2 {
            let merge_items = items.to_vec();
            rows.push(Item::action("Juntar vídeos", MenuIcon::Lucide(L::Layers), move |window, cx| {
                crate::convert_ffmpeg::merge_dialog(merge_items.clone(), window, cx);
            }));
        }
    }
    rows.push(Item::Separator);
    rows.push(Item::action(t!("Shift+tık: seçenekler"), MenuIcon::None, |_, _| {}).enabled(false));
    rows
}

/// The resolutions the options dialog offers (the shortest side; 0 is the video's own).
const RESOLUTIONS: [u32; 4] = [0, 1080, 720, 480];
const GIF_FPS: [u32; 4] = [5, 10, 15, 20];
const GIF_SIDES: [u32; 4] = [320, 480, 640, 800];
/// Where in the video a picture is taken: the first picture, then these seconds.
const FRAME_TIMES: [f64; 5] = [0.0, 1.0, 5.0, 10.0, 30.0];

/// What the dialog's rows stand for. `res`: 0 own size, then 1080, 720, 480 (a row out of range: the video's own);
/// `quality` 0 low, 1 medium, 2 high; `fps`, `side` and `time` index the lists above (out of range: the usual).
pub fn options_from_rows(res: usize, quality: usize, fps: usize, side: usize, time: usize) -> VideoOptions {
    let d = VideoOptions::default();
    VideoOptions {
        short_side: RESOLUTIONS.get(res).copied().filter(|r| *r > 0),
        quality: VideoQuality::from_row(quality),
        fps: GIF_FPS.get(fps).copied().unwrap_or(d.fps),
        gif_side: GIF_SIDES.get(side).copied().unwrap_or(d.gif_side),
        at_secs: FRAME_TIMES.get(time).copied().unwrap_or(d.at_secs),
    }
}

/// Shift+click on a target: the options that matter for it, then the conversion.
fn options_dialog(items: Vec<PathBuf>, target: VideoTarget, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Button, Choice, Kind};
    use std::cell::Cell;
    use std::rc::Rc;
    let res = Rc::new(Cell::new(0usize));
    let quality = Rc::new(Cell::new(1usize));
    let fps = Rc::new(Cell::new(1usize));
    let side = Rc::new(Cell::new(1usize));
    let time = Rc::new(Cell::new(0usize));
    let key = format!("video:{}", label(target));
    let (check, keep, reset) = crate::convert_defaults::prepare(cx, &key, &[&res, &quality, &fps, &side, &time]);
    let row = |label: &str, options: Vec<SharedString>, selected: &Rc<Cell<usize>>| Choice { label: label.to_string().into(), options, selected: selected.clone() };
    let mut choices = Vec::new();
    if matches!(
        target,
        VideoTarget::Mp4H264
            | VideoTarget::Mp4Hevc
            | VideoTarget::Mp4Av1
            | VideoTarget::MovProresProxy
            | VideoTarget::MovProresLt
            | VideoTarget::MovProres422
            | VideoTarget::MovProresHq
            | VideoTarget::MovProres4444
            | VideoTarget::FramePng
            | VideoTarget::FrameJpeg
    ) {
        let options = std::iter::once(SharedString::from(t!("Asıl boyut"))).chain(RESOLUTIONS[1..].iter().map(|r| SharedString::from(format!("{r}p")))).collect();
        choices.push(row(&t!("Çözünürlük"), options, &res));
    }
    if matches!(target, VideoTarget::Mp4H264 | VideoTarget::Mp4Hevc | VideoTarget::Mp4Av1 | VideoTarget::M4a | VideoTarget::Mp3 | VideoTarget::FrameJpeg) {
        choices.push(row(&t!("Kalite"), vec![t!("Düşük").into(), t!("Normal").into(), t!("Yüksek").into()], &quality));
    }
    if target == VideoTarget::Gif {
        choices.push(row(&t!("Saniyedeki kare"), GIF_FPS.iter().map(|f| SharedString::from(f.to_string())).collect(), &fps));
        choices.push(row(&t!("En uzun kenar"), GIF_SIDES.iter().map(|s| SharedString::from(format!("{s} px"))).collect(), &side));
    }
    if target.is_frame() {
        let options = FRAME_TIMES.iter().map(|s| SharedString::from(if *s == 0.0 { t!("İlk kare").to_string() } else { format!("{s} s") })).collect();
        choices.push(row(&t!("Zaman"), options, &time));
    }
    let title = t!("{format} biçimine dönüştür").replace("{format}", &label(target));
    let message = format!("{}: {}", t!("Seçili"), crate::i18n::items(items.len()));
    let go = Button::new(t!("Dönüştür"), Kind::Primary, move |_, _, cx| {
        if keep.get() {
            crate::convert_defaults::save(cx, &key, &[&res, &quality, &fps, &side, &time]);
        }
        crate::status_center::convert_videos(cx, items.clone(), target, options_from_rows(res.get(), quality.get(), fps.get(), side.get(), time.get()));
        Ok(())
    });
    let cancel = Button::new(t!("İptal"), Kind::Normal, |_, _, _| Ok(()));
    crate::prompt::show_with_checks(title, Some(message), choices, vec![check], vec![go, cancel], reset, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_lines_are_read() {
        assert_eq!(parse_line("P 250\r\n"), Some(Line::Progress(250)));
        assert_eq!(parse_line("P 99999"), Some(Line::Progress(1000)), "never past the end");
        assert_eq!(parse_line("OK\n"), Some(Line::Done));
        assert_eq!(parse_line("E the file is broken"), Some(Line::Failed("the file is broken".into())));
        assert_eq!(parse_line("N no sound"), Some(Line::Note("no sound".into())));
        assert_eq!(parse_line("hello"), None);
        assert_eq!(parse_line("P x"), None);
    }

    #[test]
    fn the_options_rows_stand_for_the_video_options() {
        let plain = options_from_rows(0, 1, 1, 1, 0);
        assert_eq!(plain, VideoOptions::default(), "the rows as the dialog opens: what a plain click does");
        let small = options_from_rows(3, 0, 3, 0, 2);
        assert_eq!((small.short_side, small.quality, small.fps, small.gif_side, small.at_secs), (Some(480), VideoQuality::Low, 20, 320, 5.0));
        assert_eq!(options_from_rows(1, 2, 0, 3, 4).short_side, Some(1080));
        assert_eq!(options_from_rows(99, 99, 99, 99, 99), VideoOptions::default(), "rows out of range: the usual");
    }

    #[test]
    fn only_a_selection_of_videos_gets_the_menu() {
        let p = |s: &str| PathBuf::from(s);
        assert!(!targets(&[p("a.mp4"), p("b.MKV")]).is_empty());
        assert!(targets(&[p("a.mp4"), p("notes.txt")]).is_empty());
        assert!(targets(&[]).is_empty());
        assert!(targets(&[p("a.png")]).is_empty());
    }
}
