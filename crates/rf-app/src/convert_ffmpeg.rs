//! FFmpeg / FFprobe integration for video targets that Media Foundation cannot write (Apple ProRes MOV)
//! and for fast MP4 (H.264) concatenation ("Juntar vídeos").
//!
//! Keeps everything in pure Rust std + existing crate dependencies, with cancellation, progress reporting
//! (`-progress pipe:1`), no console window flashing on Windows, and cleanup of incomplete output files.

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, ensure};
use gpui_kit::assets::IconName as L;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use rf_convert::video::{VideoOptions, VideoTarget};

use crate::convert_video::Cancelled;
use crate::theme::Palette;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Metadata extracted via `ffprobe` for a single video file.
#[derive(Clone, Debug, Default)]
struct VideoProbe {
    duration_secs: f64,
    video_codec: String,
    pix_fmt: String,
    width: u32,
    height: u32,
    fps: f64,
    has_audio: bool,
    audio_codec: String,
    sample_rate: u32,
    channels: u32,
}

fn find_tool(exe_name: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    let bin = format!("{exe_name}.exe");
    #[cfg(not(windows))]
    let bin = exe_name.to_string();

    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            let candidate = dir.join(&bin);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // Fallback for WinGet Gyan.FFmpeg package installs when PATH isn't refreshed yet.
    #[cfg(windows)]
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let pkgs = PathBuf::from(local).join("Microsoft").join("WinGet").join("Packages");
        if let Ok(entries) = std::fs::read_dir(pkgs) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("ffmpeg") {
                    if let Ok(subs) = std::fs::read_dir(entry.path()) {
                        for sub in subs.flatten() {
                            let candidate = sub.path().join("bin").join(&bin);
                            if candidate.is_file() {
                                return Some(candidate);
                            }
                        }
                    }
                    let direct = entry.path().join("bin").join(&bin);
                    if direct.is_file() {
                        return Some(direct);
                    }
                }
            }
        }
    }

    None
}

/// Returns true if `ffmpeg` is available on the system.
pub fn available() -> bool {
    find_tool("ffmpeg").is_some()
}

fn require_ffmpeg() -> anyhow::Result<PathBuf> {
    find_tool("ffmpeg").ok_or_else(|| anyhow::anyhow!("FFmpeg não encontrado neste PC. Instale o FFmpeg para usar ProRes e Juntar Vídeos."))
}

fn require_ffprobe() -> anyhow::Result<PathBuf> {
    find_tool("ffprobe").ok_or_else(|| anyhow::anyhow!("FFprobe não encontrado neste PC. Instale o FFmpeg completo para usar esta função."))
}

fn quiet_command(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

fn parse_fraction(s: &str) -> f64 {
    let s = s.trim();
    if let Some((num, den)) = s.split_once('/') {
        let n = num.parse::<f64>().unwrap_or(0.0);
        let d = den.parse::<f64>().unwrap_or(1.0);
        if d > 0.0 { n / d } else { 0.0 }
    } else {
        s.parse::<f64>().unwrap_or(0.0)
    }
}

fn probe_video(path: &Path) -> anyhow::Result<VideoProbe> {
    let ffprobe = require_ffprobe()?;
    let output = quiet_command(&ffprobe)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(path)
        .output()
        .with_context(|| format!("falha ao executar ffprobe em {}", path.display()))?;
    ensure!(output.status.success(), "ffprobe não conseguiu ler {}", path.display());

    let json: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    let mut info = VideoProbe::default();

    if let Some(d) = json.pointer("/format/duration").and_then(|v| v.as_str()).and_then(|s| s.parse::<f64>().ok()) {
        info.duration_secs = d.max(0.0);
    }

    if let Some(streams) = json.get("streams").and_then(|v| v.as_array()) {
        for s in streams {
            let kind = s.get("codec_type").and_then(|v| v.as_str()).unwrap_or("");
            if kind == "video" && info.video_codec.is_empty() {
                info.video_codec = s.get("codec_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                info.pix_fmt = s.get("pix_fmt").and_then(|v| v.as_str()).unwrap_or("").to_string();
                info.width = s.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                info.height = s.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                let fps_str = s.get("avg_frame_rate").and_then(|v| v.as_str()).unwrap_or("0/1");
                let r_fps_str = s.get("r_frame_rate").and_then(|v| v.as_str()).unwrap_or("0/1");
                let f = parse_fraction(fps_str);
                info.fps = if f > 0.1 && f <= 240.0 { f } else { parse_fraction(r_fps_str) };
                if info.duration_secs == 0.0
                    && let Some(d) = s.get("duration").and_then(|v| v.as_str()).and_then(|x| x.parse::<f64>().ok())
                {
                    info.duration_secs = d.max(0.0);
                }
            } else if kind == "audio" && !info.has_audio {
                info.has_audio = true;
                info.audio_codec = s.get("codec_name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                info.sample_rate = s.get("sample_rate").and_then(|v| v.as_str()).and_then(|x| x.parse::<u32>().ok()).unwrap_or(48_000);
                info.channels = s.get("channels").and_then(|v| v.as_u64()).unwrap_or(2) as u32;
            }
        }
    }

    Ok(info)
}

fn run_ffmpeg_with_progress(cmd: &mut Command, total_secs: f64, cancel: &AtomicBool, progress: &dyn Fn(u32)) -> anyhow::Result<()> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().context("falha ao iniciar o FFmpeg")?;
    let stdout = child.stdout.take().context("sem pipe de saída do FFmpeg")?;
    let stderr = child.stderr.take().context("sem pipe de erro do FFmpeg")?;

    let stderr_handle = std::thread::spawn(move || {
        let mut tail = String::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tail.len() > 2000 {
                tail.clear();
            }
            tail.push_str(&line);
            tail.push('\n');
        }
        tail
    });

    let (tx, rx) = std::sync::mpsc::channel::<u32>();
    let reader_handle = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(val) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                if let Ok(us) = val.trim().parse::<u64>() {
                    if total_secs > 0.0 {
                        let secs = us as f64 / 1_000_000.0;
                        let permille = ((secs / total_secs) * 1000.0).clamp(0.0, 999.0) as u32;
                        let _ = tx.send(permille);
                    }
                }
            }
        }
    });

    let mut cancelled = false;
    loop {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = child.kill();
            break;
        }
        while let Ok(p) = rx.try_recv() {
            progress(p);
        }
        if let Some(_status) = child.try_wait()? {
            break;
        }
        std::thread::sleep(Duration::from_millis(80));
    }

    let status = child.wait()?;
    let _ = reader_handle.join();
    let stderr_tail = stderr_handle.join().unwrap_or_default();

    if cancelled {
        return Err(Cancelled.into());
    }
    if !status.success() {
        let last_line = stderr_tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("erro desconhecido");
        anyhow::bail!("FFmpeg falhou: {last_line}");
    }
    progress(1000);
    Ok(())
}

/// Converts `source` to an Apple ProRes QuickTime MOV file using FFmpeg (`prores_ks`).
pub fn convert_prores(
    source: &Path,
    target: VideoTarget,
    options: &VideoOptions,
    cancel: &AtomicBool,
    progress: &dyn Fn(u32),
) -> anyhow::Result<PathBuf> {
    let ffmpeg = require_ffmpeg()?;
    let (profile, pix_fmt) = target.prores_profile().ok_or_else(|| anyhow::anyhow!("perfil ProRes inválido"))?;
    let dir = source.parent().ok_or_else(|| anyhow::anyhow!("{} não tem pasta", source.display()))?;
    let dest = rf_convert::video::reserve_new(dir, &rf_convert::target_name(source, "mov"))?;

    let probe = probe_video(source).unwrap_or_default();
    let mut cmd = quiet_command(&ffmpeg);
    cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1", "-nostats", "-i"])
        .arg(source);

    if let Some(short) = options.short_side {
        // Scale down only if larger, preserving aspect ratio and even dimensions.
        let filter = if probe.width > 0 && probe.height > 0 {
            let (nw, nh) = rf_convert::video::fit_short_side(probe.width, probe.height, Some(short));
            format!("scale={nw}:{nh}:flags=lanczos")
        } else {
            format!("scale='if(gt(iw,ih),-2,min(iw,{short}))':'if(gt(iw,ih),min(ih,{short}),-2)'")
        };
        cmd.args(["-vf", &filter]);
    }

    cmd.args([
        "-c:v", "prores_ks",
        "-profile:v", profile,
        "-vendor", "apl0",
        "-pix_fmt", pix_fmt,
        "-c:a", "pcm_s16le",
        "-ar", "48000",
        "-f", "mov",
    ])
    .arg(&dest);

    log::info!("ffmpeg prores: {} -> {} (profile {profile}, pix_fmt {pix_fmt})", source.display(), dest.display());

    match run_ffmpeg_with_progress(&mut cmd, probe.duration_secs, cancel, progress) {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

fn can_stream_copy(probes: &[VideoProbe]) -> bool {
    let Some(first) = probes.first() else { return false };
    if first.video_codec.is_empty() || first.width == 0 || first.height == 0 {
        return false;
    }
    probes.iter().all(|p| {
        p.video_codec == first.video_codec
            && p.pix_fmt == first.pix_fmt
            && p.width == first.width
            && p.height == first.height
            && (p.fps - first.fps).abs() < 0.05
            && p.has_audio == first.has_audio
            && (!p.has_audio || (p.audio_codec == first.audio_codec && p.sample_rate == first.sample_rate && p.channels == first.channels))
    })
}

fn concat_escape(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('\'', "'\\''")
}

/// Joins 2+ videos into a single MP4 (H.264 + AAC) preview file.
/// Uses instant stream copy when all clips match technically; otherwise normalizes resolution, FPS and audio automatically.
pub fn merge_videos(sources: &[PathBuf], output_name: &str, cancel: &AtomicBool, progress: &dyn Fn(u32)) -> anyhow::Result<PathBuf> {
    ensure!(sources.len() >= 2, "selecione pelo menos 2 vídeos para juntar");
    let ffmpeg = require_ffmpeg()?;
    let dir = sources[0].parent().ok_or_else(|| anyhow::anyhow!("pasta de destino inválida"))?;

    let mut clean_name = output_name.trim().to_string();
    if clean_name.is_empty() {
        clean_name = "merged.mp4".into();
    }
    if !clean_name.to_ascii_lowercase().ends_with(".mp4") {
        clean_name.push_str(".mp4");
    }

    let dest = rf_convert::video::reserve_new(dir, &clean_name)?;

    let probes: Vec<VideoProbe> = sources
        .iter()
        .map(|s| probe_video(s))
        .collect::<anyhow::Result<Vec<_>>>()
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&dest);
        })?;

    let total_secs: f64 = probes.iter().map(|p| p.duration_secs).sum();
    let stream_copy = can_stream_copy(&probes);
    log::info!("ffmpeg merge: {} clips -> {} (stream_copy={stream_copy})", sources.len(), dest.display());
    let result = if stream_copy {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        let list_path = std::env::temp_dir().join(format!("rf-concat-{}-{stamp}.txt", std::process::id()));
        let mut content = String::new();
        for s in sources {
            content.push_str(&format!("file '{}'\n", concat_escape(s)));
        }
        std::fs::write(&list_path, content)?;

        let mut cmd = quiet_command(&ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1", "-nostats", "-f", "concat", "-safe", "0", "-i"])
            .arg(&list_path)
            .args(["-c", "copy", "-movflags", "+faststart"])
            .arg(&dest);

        let r = run_ffmpeg_with_progress(&mut cmd, total_secs, cancel, progress);
        let _ = std::fs::remove_file(&list_path);
        r
    } else {
        let first = &probes[0];
        let target_w = if first.width >= 2 { first.width & !1 } else { 1920 };
        let target_h = if first.height >= 2 { first.height & !1 } else { 1080 };
        let target_fps = if first.fps >= 10.0 && first.fps <= 120.0 { first.fps.round() as u32 } else { 30 };

        let mut cmd = quiet_command(&ffmpeg);
        cmd.args(["-y", "-hide_banner", "-loglevel", "error", "-progress", "pipe:1", "-nostats"]);

        for s in sources {
            cmd.arg("-i").arg(s);
        }

        let mut filter = String::new();
        let mut concat_inputs = String::new();
        for (i, p) in probes.iter().enumerate() {
            filter.push_str(&format!(
                "[{i}:v]scale={target_w}:{target_h}:force_original_aspect_ratio=decrease,pad={target_w}:{target_h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={target_fps},format=yuv420p[v{i}];"
            ));
            if p.has_audio {
                filter.push_str(&format!("[{i}:a]aresample=48000,aformat=channel_layouts=stereo[a{i}];"));
            } else {
                let dur = if p.duration_secs > 0.05 { p.duration_secs } else { 0.1 };
                filter.push_str(&format!("anullsrc=channel_layout=stereo:sample_rate=48000,atrim=duration={dur:.3}[a{i}];"));
            }
            concat_inputs.push_str(&format!("[v{i}][a{i}]"));
        }
        filter.push_str(&format!("{concat_inputs}concat=n={}:v=1:a=1[vout][aout]", sources.len()));

        cmd.args([
            "-filter_complex", &filter,
            "-map", "[vout]",
            "-map", "[aout]",
            "-c:v", "libx264",
            "-preset", "veryfast",
            "-crf", "22",
            "-pix_fmt", "yuv420p",
            "-c:a", "aac",
            "-b:a", "192k",
            "-movflags", "+faststart",
        ])
        .arg(&dest);

        run_ffmpeg_with_progress(&mut cmd, total_secs, cancel, progress)
    };

    match result {
        Ok(()) => Ok(dest),
        Err(e) => {
            let _ = std::fs::remove_file(&dest);
            Err(e)
        }
    }
}

/// Interactive list view shown inside the "Juntar vídeos (MP4)" dialog so the user can check and fix clip order.
struct MergeListView {
    order: Rc<RefCell<Vec<PathBuf>>>,
    output_name: Rc<RefCell<String>>,
}

impl Render for MergeListView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::for_window(window);
        let items = self.order.borrow().clone();
        let len = items.len();
        let out_name = self.output_name.borrow().clone();

        v_flex()
            .w_full()
            .gap(px(6.))
            .child(
                v_flex()
                    .id("merge-video-list")
                    .w_full()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .children(items.into_iter().enumerate().map(|(i, path)| {
                        let name = rf_core::history::display_name(&path);
                        let order_up = self.order.clone();
                        let order_dn = self.order.clone();
                        h_flex()
                            .w_full()
                            .items_center()
                            .justify_between()
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(p.card_bg)
                            .border_1()
                            .border_color(p.border)
                            .child(
                                h_flex()
                                    .gap(px(8.))
                                    .items_center()
                                    .min_w_0()
                                    .child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(p.text_secondary).child(format!("{}.", i + 1)))
                                    .child(div().text_sm().text_color(p.text).truncate().child(name)),
                            )
                            .child(
                                h_flex()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .id(("merge-up", i))
                                            .px(px(5.))
                                            .py(px(3.))
                                            .rounded(px(4.))
                                            .cursor_pointer()
                                            .when(i > 0, |d| {
                                                d.hover(|s| s.bg(p.hover)).on_click(cx.listener(move |_, _, _, cx| {
                                                    order_up.borrow_mut().swap(i, i - 1);
                                                    cx.notify();
                                                }))
                                            })
                                            .when(i == 0, |d| d.opacity(0.35))
                                            .child(Icon::new(L::ChevronUp).size(px(14.)).text_color(p.text)),
                                    )
                                    .child(
                                        div()
                                            .id(("merge-dn", i))
                                            .px(px(5.))
                                            .py(px(3.))
                                            .rounded(px(4.))
                                            .cursor_pointer()
                                            .when(i + 1 < len, |d| {
                                                d.hover(|s| s.bg(p.hover)).on_click(cx.listener(move |_, _, _, cx| {
                                                    order_dn.borrow_mut().swap(i, i + 1);
                                                    cx.notify();
                                                }))
                                            })
                                            .when(i + 1 >= len, |d| d.opacity(0.35))
                                            .child(Icon::new(L::ChevronDown).size(px(14.)).text_color(p.text)),
                                    ),
                            )
                    })),
            )
            .child(
                div()
                    .pt(px(4.))
                    .text_xs()
                    .text_color(p.text_secondary)
                    .child(format!("Saída: {out_name} (MP4 H.264 — automático: cópia rápida ou padronizado)")),
            )
    }
}

/// Opens the native dialog to review/reorder selected videos and merge them into a single MP4 (H.264).
pub fn merge_dialog(mut items: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    use crate::prompt::{Body, Button, Kind};

    items.sort_by(|a, b| rf_convert::natural_cmp(&rf_core::history::display_name(a), &rf_core::history::display_name(b)));
    let stem = items
        .first()
        .and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "video".into());
    let default_out = format!("{stem}_junto.mp4");

    let order = Rc::new(RefCell::new(items));
    let output_name = Rc::new(RefCell::new(default_out));
    let order_for_btn = order.clone();
    let out_for_btn = output_name.clone();

    let body: crate::prompt::MakeBody = Box::new(move |_submit, _window, cx| {
        let view = cx.new(|_| MergeListView { order: order.clone(), output_name: output_name.clone() });
        Body {
            view: view.into(),
            has_keys: Rc::new(|_, _| false),
            enter: Rc::new(|_, _, _| {}),
        }
    });

    let go = Button::new("Juntar", Kind::Primary, move |_, _, cx| {
        let files = order_for_btn.borrow().clone();
        let out = out_for_btn.borrow().clone();
        crate::status_center::merge_videos(cx, files, out);
        Ok(())
    });
    let cancel = Button::cancel();
    crate::prompt::show_form(
        "Juntar vídeos (MP4)",
        Some("Use as setas para ajustar a ordem dos clipes antes de juntar.".to_string()),
        body,
        vec![go, cancel],
        window,
        cx,
    );
}
