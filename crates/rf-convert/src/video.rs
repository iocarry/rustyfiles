//! The video family of the converter: which files are videos, what they can become, and the pure numbers of the work (bitrates, sizes,
//! the GIF's frame plan, the command line of the helper process that does the work). The work itself is Windows' Media Foundation, in
//! `rf_win::convert_video`, run in a helper process of its own (`rustyfiles.exe --convert-video-helper`) so that a driver or a decoder
//! that crashes cannot take the file manager down.

use std::path::{Path, PathBuf};

/// What a video can be turned into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoTarget {
    /// MP4 with H.264 video and AAC audio.
    Mp4H264,
    /// MP4 with HEVC video and AAC audio (offered only where the PC has an HEVC encoder).
    Mp4Hevc,
    /// MP4 with AV1 video and AAC audio (offered only where the PC has an AV1 encoder: a recent graphics card's).
    Mp4Av1,
    /// The sound alone, AAC in an M4A file.
    M4a,
    Mp3,
    Wav,
    /// An animated GIF.
    Gif,
    /// One picture of the video.
    FramePng,
    FrameJpeg,
    /// QuickTime MOV with Apple ProRes (encoded via FFmpeg).
    MovProresProxy,
    MovProresLt,
    MovProres422,
    MovProresHq,
    MovProres4444,
}

impl VideoTarget {
    /// Every native target, in the order the menu shows them.
    pub const ALL: [VideoTarget; 9] = [Self::Mp4H264, Self::Mp4Hevc, Self::Mp4Av1, Self::M4a, Self::Mp3, Self::Wav, Self::Gif, Self::FramePng, Self::FrameJpeg];

    /// Apple ProRes QuickTime MOV profiles, encoded through FFmpeg (`prores_ks`).
    pub const PRORES_ALL: [VideoTarget; 5] = [Self::MovProresProxy, Self::MovProresLt, Self::MovProres422, Self::MovProresHq, Self::MovProres4444];

    /// The extension of the file this makes, without the dot.
    pub fn ext(self) -> &'static str {
        match self {
            Self::Mp4H264 | Self::Mp4Hevc | Self::Mp4Av1 => "mp4",
            Self::MovProresProxy | Self::MovProresLt | Self::MovProres422 | Self::MovProresHq | Self::MovProres4444 => "mov",
            Self::M4a => "m4a",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
            Self::Gif => "gif",
            Self::FramePng => "png",
            Self::FrameJpeg => "jpg",
        }
    }

    /// The word the helper's command line and the CLI know the target by (two targets share the extension `mp4`).
    pub fn key(self) -> &'static str {
        match self {
            Self::Mp4H264 => "h264",
            Self::Mp4Hevc => "hevc",
            Self::Mp4Av1 => "av1",
            Self::MovProresProxy => "prores_proxy",
            Self::MovProresLt => "prores_lt",
            Self::MovProres422 => "prores_422",
            Self::MovProresHq => "prores_hq",
            Self::MovProres4444 => "prores_4444",
            other => other.ext(),
        }
    }

    /// The target a CLI word or a helper key names (`mp4` is H.264, `h265` is HEVC, `av1` is AV1), in any case.
    pub fn of_key(word: &str) -> Option<Self> {
        Some(match word.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "mp4" | "h264" | "avc" => Self::Mp4H264,
            "hevc" | "h265" => Self::Mp4Hevc,
            "av1" => Self::Mp4Av1,
            "prores_proxy" | "prores-proxy" => Self::MovProresProxy,
            "prores_lt" | "prores-lt" => Self::MovProresLt,
            "mov" | "prores" | "prores422" | "prores_422" | "prores-422" => Self::MovProres422,
            "prores_hq" | "prores-hq" | "prores422hq" => Self::MovProresHq,
            "prores_4444" | "prores-4444" | "prores4444" => Self::MovProres4444,
            "m4a" | "aac" => Self::M4a,
            "mp3" => Self::Mp3,
            "wav" => Self::Wav,
            "gif" => Self::Gif,
            "png" => Self::FramePng,
            "jpg" | "jpeg" => Self::FrameJpeg,
            _ => return None,
        })
    }

    /// The name in the menu where it is the same in every language (the others are said by the interface).
    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4H264 => "MP4 (H.264)",
            Self::Mp4Hevc => "MP4 (HEVC)",
            Self::Mp4Av1 => "MP4 (AV1)",
            Self::MovProresProxy => "ProRes 422 Proxy",
            Self::MovProresLt => "ProRes 422 LT",
            Self::MovProres422 => "ProRes 422",
            Self::MovProresHq => "ProRes 422 HQ",
            Self::MovProres4444 => "ProRes 4444",
            Self::M4a => "M4A (AAC)",
            Self::Mp3 => "MP3",
            Self::Wav => "WAV",
            Self::Gif => "GIF",
            Self::FramePng => "PNG",
            Self::FrameJpeg => "JPEG",
        }
    }

    /// Whether this target is an Apple ProRes MOV (handled by FFmpeg instead of Media Foundation).
    pub fn is_prores(self) -> bool {
        matches!(self, Self::MovProresProxy | Self::MovProresLt | Self::MovProres422 | Self::MovProresHq | Self::MovProres4444)
    }

    /// The FFmpeg `prores_ks` `-profile:v` index and pixel format for a ProRes target.
    pub fn prores_profile(self) -> Option<(&'static str, &'static str)> {
        Some(match self {
            Self::MovProresProxy => ("0", "yuv422p10le"),
            Self::MovProresLt => ("1", "yuv422p10le"),
            Self::MovProres422 => ("2", "yuv422p10le"),
            Self::MovProresHq => ("3", "yuv422p10le"),
            Self::MovProres4444 => ("4", "yuva444p10le"),
            _ => return None,
        })
    }

    /// Whether the target needs the video's picture (and so an AV1, HEVC or H.264 encoder, a frame size).
    pub fn has_picture(self) -> bool {
        !matches!(self, Self::M4a | Self::Mp3 | Self::Wav)
    }

    /// Whether the target is the sound only.
    pub fn is_audio(self) -> bool {
        matches!(self, Self::M4a | Self::Mp3 | Self::Wav)
    }

    /// Whether the target is one still picture.
    pub fn is_frame(self) -> bool {
        matches!(self, Self::FramePng | Self::FrameJpeg)
    }
}

/// The extensions (lower case, no dot) of the files taken as videos: whatever Media Foundation opens. `ts` is left out on purpose: in
/// a programmer's folder it is TypeScript far more often than a transport stream (a `.m2ts` or `.mts` is the camera's).
const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "mkv", "avi", "wmv", "asf", "3gp", "3g2", "webm", "mpg", "mpeg", "m2ts", "mts", "mxf", "dvr-ms", "wtv"];

/// Whether a file with this extension (lower case, no dot) is a video the converter takes.
pub fn is_video(ext: &str) -> bool {
    VIDEO_EXTS.contains(&ext)
}

/// What the PC's Windows can encode that not every PC can (asked of Media Foundation, see `rf_win::convert_video::encoders`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoders {
    /// An HEVC video encoder (the graphics card's or the HEVC Video Extensions').
    pub hevc: bool,
    /// An AV1 video encoder (a recent graphics card's: NVIDIA RTX 40, AMD RX 7000, Intel Arc; or an add-on).
    pub av1: bool,
    /// An MP3 encoder (Windows 11 no longer ships one; some PCs have one from an older Windows or an add-on).
    pub mp3: bool,
}

/// The targets to offer for a selection of files with these extensions (lower case, no dot): nothing unless every file is a video
/// (the entry is for a selection that converts whole). Targets that need an encoder the PC lacks are left out.
pub fn video_targets<'a>(exts: impl IntoIterator<Item = &'a str>, have: Encoders) -> Vec<VideoTarget> {
    let mut any = false;
    for ext in exts {
        if !is_video(ext) {
            return Vec::new();
        }
        any = true;
    }
    if !any {
        return Vec::new();
    }
    VideoTarget::ALL.into_iter().filter(|t| (have.hevc || *t != VideoTarget::Mp4Hevc) && (have.av1 || *t != VideoTarget::Mp4Av1) && (have.mp3 || *t != VideoTarget::Mp3)).collect()
}

/// How good a video or a sound is made: the bits it may use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VideoQuality {
    Low,
    Medium,
    High,
}

impl VideoQuality {
    /// From the CLI's 1-100 `--quality` (the picture converter's scale): its usual 90 is Medium, so a plain command gives the middle.
    pub fn from_percent(q: u8) -> Self {
        match q {
            0..=40 => Self::Low,
            41..=90 => Self::Medium,
            _ => Self::High,
        }
    }

    /// From the options dialog's row: 0 low, 1 medium, 2 high (anything else medium).
    pub fn from_row(i: usize) -> Self {
        match i {
            0 => Self::Low,
            2 => Self::High,
            _ => Self::Medium,
        }
    }

    /// Bits per pixel of a frame, for H.264 (HEVC needs [`HEVC_SHARE`] of it for the same look).
    fn bits_per_pixel(self) -> f64 {
        match self {
            Self::Low => 0.045,
            Self::Medium => 0.08,
            Self::High => 0.13,
        }
    }

    /// The picture quality (1-100) of a JPEG frame.
    pub fn jpeg_quality(self) -> u8 {
        match self {
            Self::Low => 70,
            Self::Medium => 90,
            Self::High => 97,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    fn of_key(s: &str) -> Option<Self> {
        Some(match s {
            "low" => Self::Low,
            "medium" => Self::Medium,
            "high" => Self::High,
            _ => return None,
        })
    }
}

/// What share of H.264's bits HEVC needs for the same look.
pub const HEVC_SHARE: f64 = 0.65;
/// What share of H.264's bits AV1 needs for the same look (a hardware encoder is not as sparing as the best software one).
pub const AV1_SHARE: f64 = 0.55;

/// The most frames a GIF gets: more would be a file of hundreds of megabytes. A longer video gets fewer frames a second instead.
pub const GIF_MAX_FRAMES: u32 = 600;

/// How a video is converted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VideoOptions {
    /// The shortest side of the result in pixels (1080 for "1080p"); a smaller video is left as it is. `None`: the video's own size.
    pub short_side: Option<u32>,
    pub quality: VideoQuality,
    /// Frames a second of a GIF.
    pub fps: u32,
    /// The longest side of a GIF in pixels.
    pub gif_side: u32,
    /// Where in the video the picture is taken, in seconds (a time past the end gives the last frame).
    pub at_secs: f64,
}

impl Default for VideoOptions {
    fn default() -> Self {
        Self { short_side: None, quality: VideoQuality::Medium, fps: 10, gif_side: 480, at_secs: 0.0 }
    }
}

/// The size a `w` x `h` video is made at when its shortest side may be `limit` pixels: never bigger than it is, the same shape, and
/// both sides even (an encoder wants that). No limit: the own size, made even.
pub fn fit_short_side(w: u32, h: u32, limit: Option<u32>) -> (u32, u32) {
    let even = |v: u32| (v & !1).max(2);
    let short = w.min(h);
    match limit {
        Some(l) if l >= 2 && l < short => {
            // (to the nearest even number, not down: 853.3 becomes 854)
            let scale = |v: u32| even(((v as f64 * l as f64 / short as f64 / 2.0).round() * 2.0) as u32);
            (scale(w), scale(h))
        }
        _ => (even(w), even(h)),
    }
}

/// The size of a GIF of a `w` x `h` video whose longest side may be `side` pixels (never bigger, the same shape, no side below 1).
pub fn fit_long_side(w: u32, h: u32, side: u32) -> (u32, u32) {
    let long = w.max(h);
    let side = side.max(1);
    if long <= side {
        return (w.max(1), h.max(1));
    }
    let scale = |v: u32| ((v as u64 * side as u64 + long as u64 / 2) / long as u64).max(1) as u32;
    (scale(w), scale(h))
}

/// The bitrate (bits a second) of a `w` x `h` video at `fps` frames a second (clamped to 1 to 120).
pub fn video_bitrate(w: u32, h: u32, fps: f64, quality: VideoQuality, hevc: bool) -> u32 {
    video_bitrate_share(w, h, fps, quality, if hevc { HEVC_SHARE } else { 1.0 })
}

/// [`video_bitrate`] with the share of H.264's bits the codec needs ([`HEVC_SHARE`], [`AV1_SHARE`], 1 for H.264).
pub fn video_bitrate_share(w: u32, h: u32, fps: f64, quality: VideoQuality, share: f64) -> u32 {
    let bits = w as f64 * h as f64 * fps.clamp(1.0, 120.0) * quality.bits_per_pixel() * share;
    (bits as u64).clamp(250_000, 60_000_000) as u32
}

/// The frame rate the pictures of a video really have, from the times (100 ns units, in any order: B-frames are out of order) of
/// some of its first pictures. `None` for fewer than 8 pictures or times that do not move. A container can state a rate that is not
/// the real one (an MKV through Windows' source says 15 for a 30 frames-a-second video), and an encoder told the wrong rate drops
/// pictures to meet it.
pub fn rate_from_times(times: &[i64]) -> Option<f64> {
    if times.len() < 8 {
        return None;
    }
    // (the middle gap between pictures once in order: the pictures of a short run are not all there when B-frames come later, so
    // the span of the times is no measure, and a few missing pictures make a few long gaps that the middle one ignores)
    let mut sorted = times.to_vec();
    sorted.sort_unstable();
    let mut gaps: Vec<i64> = sorted.windows(2).map(|w| w[1] - w[0]).filter(|g| *g > 0).collect();
    gaps.sort_unstable();
    let middle = *gaps.get(gaps.len() / 2)?;
    Some(1e7 / middle as f64)
}

/// A frame rate as the numerator and denominator an encoder is told: a common rate (23.976, 24, 25, 29.97, 30, 50, 59.94, 60...)
/// when `fps` is within 1.5 % of one, else the nearest whole number (never below 1 or above 120).
pub fn nice_rate(fps: f64) -> (u32, u32) {
    const COMMON: [(u32, u32); 10] = [(24_000, 1001), (24, 1), (25, 1), (30_000, 1001), (30, 1), (50, 1), (60_000, 1001), (60, 1), (120, 1), (15, 1)];
    // (an exact one first: 29.97 is NTSC, 30.0 is 30; then the nearest within a measuring error, whole rates before NTSC ones)
    for tolerance in [0.0005, 0.015] {
        for (n, d) in COMMON.iter().filter(|(_, d)| *d == 1).chain(COMMON.iter().filter(|(_, d)| *d != 1)) {
            let rate = *n as f64 / *d as f64;
            if (fps - rate).abs() <= rate * tolerance {
                return (*n, *d);
            }
        }
    }
    (fps.round().clamp(1.0, 120.0) as u32, 1)
}

/// The AAC encoder of Windows takes four rates only: 96, 128, 160 and 192 kbit/s (in bytes a second).
pub fn aac_bytes_per_sec(quality: VideoQuality) -> u32 {
    match quality {
        VideoQuality::Low => 12_000,
        VideoQuality::Medium => 16_000,
        VideoQuality::High => 24_000,
    }
}

/// The MP3 encoder of Windows: 128, 192 and 256 kbit/s (in bytes a second).
pub fn mp3_bytes_per_sec(quality: VideoQuality) -> u32 {
    match quality {
        VideoQuality::Low => 16_000,
        VideoQuality::Medium => 24_000,
        VideoQuality::High => 32_000,
    }
}

/// The frames a second a GIF of a video `duration_secs` long gets: what was asked for, less when that would pass [`GIF_MAX_FRAMES`]
/// (never below 1). An unknown length (0) keeps the asked rate.
pub fn gif_fps(asked: u32, duration_secs: f64) -> f64 {
    let asked = asked.clamp(1, 30) as f64;
    if duration_secs > 0.0 { asked.min(GIF_MAX_FRAMES as f64 / duration_secs).max(1.0) } else { asked }
}

/// The delay, in hundredths of a second, of the GIF frame on the grid of `fps` frames a second at position `k`: the gap to the next
/// one, rounded so that the whole animation does not drift (15 frames a second gives 7, 6, 7, 7, 6...).
pub fn gif_delay(k: u64, fps: f64) -> u16 {
    let at = |n: u64| (100.0 * n as f64 / fps).round() as u64;
    (at(k + 1) - at(k)).clamp(2, 65_535) as u16
}

/// One conversion as the helper process is told it: the files, the target and the options. Written as the helper's arguments and read
/// back from them.
#[derive(Clone, Debug, PartialEq)]
pub struct VideoJob {
    pub source: PathBuf,
    /// The new file, already created (empty) by the caller: the helper writes into it and never makes a name of its own.
    pub dest: PathBuf,
    pub target: VideoTarget,
    pub options: VideoOptions,
}

impl VideoJob {
    /// The arguments after the helper's flag.
    pub fn to_args(&self) -> Vec<String> {
        vec![
            self.source.to_string_lossy().into_owned(),
            self.dest.to_string_lossy().into_owned(),
            self.target.key().into(),
            self.options.short_side.unwrap_or(0).to_string(),
            self.options.quality.key().into(),
            self.options.fps.to_string(),
            self.options.gif_side.to_string(),
            format!("{}", (self.options.at_secs.max(0.0) * 1000.0).round() as u64),
        ]
    }

    /// The job the arguments say; `None` when they do not make one (the helper then does nothing).
    pub fn from_args(args: &[String]) -> Option<Self> {
        let [source, dest, target, short, quality, fps, gif_side, at_ms] = args else { return None };
        let short: u32 = short.parse().ok()?;
        Some(Self {
            source: PathBuf::from(source),
            dest: PathBuf::from(dest),
            target: VideoTarget::of_key(target)?,
            options: VideoOptions {
                short_side: (short > 0).then_some(short),
                quality: VideoQuality::of_key(quality)?,
                fps: fps.parse::<u32>().ok()?.clamp(1, 30),
                gif_side: gif_side.parse::<u32>().ok()?.clamp(16, 4096),
                at_secs: at_ms.parse::<u64>().ok()? as f64 / 1000.0,
            },
        })
    }
}

/// Makes a NEW empty file in `dir` named `name`, or `name (2)`, `name (3)`... when that is taken (the number goes before the
/// extension), and gives its path. Never opens an existing file: the name is taken with create-new, so two conversions running at once
/// cannot pick the same one. Like [`crate::write_new`], for a result too big to hold in memory that a helper process writes itself.
pub fn reserve_new(dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    for n in 1u32.. {
        let path = dir.join(crate::candidate_name(name, n));
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("the loop only ends by returning")
}

/// An animated GIF written frame by frame (a video's frames are never held whole: 600 frames of 480 px would be 500 MB). Frames are
/// 8-bit RGBA; each gets its own palette (the `gif` crate's NeuQuant), which keeps colours right where a scene changes.
pub struct GifWriter<W: std::io::Write> {
    encoder: gif::Encoder<W>,
    width: u16,
    height: u16,
    frames: u32,
}

impl<W: std::io::Write> GifWriter<W> {
    /// Starts a GIF of `width` x `height` pixels that plays for ever.
    pub fn new(out: W, width: u32, height: u32) -> anyhow::Result<Self> {
        anyhow::ensure!((1..=65_535).contains(&width) && (1..=65_535).contains(&height), "a GIF cannot be {width}x{height}");
        let mut encoder = gif::Encoder::new(out, width as u16, height as u16, &[])?;
        encoder.set_repeat(gif::Repeat::Infinite)?;
        Ok(Self { encoder, width: width as u16, height: height as u16, frames: 0 })
    }

    /// Adds a frame shown for `delay_cs` hundredths of a second. `rgba` is destroyed (the palette work happens in it).
    pub fn push(&mut self, rgba: &mut [u8], delay_cs: u16) -> anyhow::Result<()> {
        anyhow::ensure!(rgba.len() == self.width as usize * self.height as usize * 4, "the frame's data does not fit the GIF's size");
        // (transparent pixels are not made: a video's frames are all solid)
        let mut frame = gif::Frame::from_rgba_speed(self.width, self.height, rgba, 10);
        frame.delay = delay_cs;
        self.encoder.write_frame(&frame)?;
        self.frames += 1;
        Ok(())
    }

    /// Ends the file and gives the writer back; how many frames it has is `frames()`.
    pub fn finish(self) -> anyhow::Result<W> {
        Ok(self.encoder.into_inner()?)
    }

    pub fn frames(&self) -> u32 {
        self.frames
    }
}

/// Turns a picture of `w` x `h` pixels (8-bit RGBA) by `degrees` clockwise (0, 90, 180 or 270; anything else leaves it). Gives the
/// new size and pixels. Phones film sideways and say how to turn the picture; the converter's still pictures and GIFs do the turning
/// themselves (an MP4 carries the same note on to its new file).
pub fn rotate_rgba(rgba: &[u8], w: u32, h: u32, degrees: u32) -> (u32, u32, Vec<u8>) {
    let (w, h) = (w as usize, h as usize);
    let px = |x: usize, y: usize| &rgba[(y * w + x) * 4..(y * w + x) * 4 + 4];
    match degrees % 360 {
        90 => {
            // (the new picture is h wide and w high: its (x, y) is the old (y, h-1-x)... turned clockwise, the old bottom-left is the new top-left)
            let mut out = Vec::with_capacity(rgba.len());
            for y in 0..w {
                for x in 0..h {
                    out.extend_from_slice(px(y, h - 1 - x));
                }
            }
            (h as u32, w as u32, out)
        }
        180 => {
            let mut out = Vec::with_capacity(rgba.len());
            for y in (0..h).rev() {
                for x in (0..w).rev() {
                    out.extend_from_slice(px(x, y));
                }
            }
            (w as u32, h as u32, out)
        }
        270 => {
            let mut out = Vec::with_capacity(rgba.len());
            for y in 0..w {
                for x in 0..h {
                    out.extend_from_slice(px(w - 1 - y, x));
                }
            }
            (h as u32, w as u32, out)
        }
        _ => (w as u32, h as u32, rgba.to_vec()),
    }
}

/// The help the CLI prints for the video words.
pub const CLI_WORDS: &str = "mp4|hevc|av1|m4a|mp3|wav";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_of_videos_is_offered_the_video_targets_and_nothing_else_is() {
        let every = Encoders { hevc: true, av1: true, mp3: true };
        let all = video_targets(["mp4", "mkv"], every);
        assert_eq!(all, VideoTarget::ALL.to_vec());
        let no_hevc = video_targets(["mov"], Encoders { hevc: false, av1: false, mp3: true });
        assert!(!no_hevc.contains(&VideoTarget::Mp4Hevc), "HEVC only where the PC has the encoder");
        assert!(!no_hevc.contains(&VideoTarget::Mp4Av1), "AV1 only where the PC has the encoder");
        assert!(video_targets(["mov"], Encoders { hevc: false, av1: true, mp3: false }).contains(&VideoTarget::Mp4Av1));
        assert!(!video_targets(["mov"], Encoders::default()).contains(&VideoTarget::Mp3), "MP3 only where the PC has the encoder");
        assert!(no_hevc.contains(&VideoTarget::Mp4H264) && no_hevc.contains(&VideoTarget::Gif));
        assert!(video_targets(["mp4", "txt"], every).is_empty(), "not all videos");
        assert!(video_targets([], every).is_empty());
        assert!(video_targets(["ts"], every).is_empty(), "a .ts is TypeScript until proven otherwise");
        assert!(video_targets(["gif"], every).is_empty(), "a gif is a picture, the picture converter's");
    }

    #[test]
    fn the_cli_words_name_the_targets() {
        assert_eq!(VideoTarget::of_key("MP4"), Some(VideoTarget::Mp4H264));
        assert_eq!(VideoTarget::of_key(".h265"), Some(VideoTarget::Mp4Hevc));
        assert_eq!(VideoTarget::of_key("AV1"), Some(VideoTarget::Mp4Av1));
        assert_eq!(VideoTarget::of_key("jpeg"), Some(VideoTarget::FrameJpeg));
        assert_eq!(VideoTarget::of_key("docx"), None);
        for t in VideoTarget::ALL {
            assert_eq!(VideoTarget::of_key(t.key()), Some(t), "{t:?} is found again by its own key");
        }
    }

    #[test]
    fn a_size_keeps_its_shape_stays_even_and_never_grows() {
        assert_eq!(fit_short_side(1920, 1080, Some(720)), (1280, 720));
        assert_eq!(fit_short_side(1080, 1920, Some(720)), (720, 1280), "a portrait video limits its short side too");
        assert_eq!(fit_short_side(1920, 1080, None), (1920, 1080));
        assert_eq!(fit_short_side(640, 360, Some(1080)), (640, 360), "never bigger");
        assert_eq!(fit_short_side(1919, 1079, None), (1918, 1078), "odd sides are made even");
        assert_eq!(fit_short_side(3840, 2160, Some(480)), (854, 480));
        assert_eq!(fit_long_side(1920, 1080, 480), (480, 270));
        assert_eq!(fit_long_side(200, 100, 480), (200, 100));
    }

    #[test]
    fn the_bitrate_follows_the_picture_and_stays_in_bounds() {
        let q = VideoQuality::Medium;
        let hd = video_bitrate(1920, 1080, 30.0, q, false);
        assert!((4_500_000..5_500_000).contains(&hd), "1080p30 at medium is about 5 Mbit/s, got {hd}");
        assert!(video_bitrate(1920, 1080, 30.0, q, true) < hd, "HEVC needs less");
        assert!(video_bitrate_share(1920, 1080, 30.0, q, AV1_SHARE) < video_bitrate(1920, 1080, 30.0, q, true), "AV1 needs less still");
        assert!(video_bitrate(1920, 1080, 30.0, VideoQuality::High, false) > hd);
        assert!(video_bitrate(1920, 1080, 30.0, VideoQuality::Low, false) < hd);
        assert_eq!(video_bitrate(64, 64, 1.0, q, false), 250_000, "a floor");
        assert_eq!(video_bitrate(7680, 4320, 120.0, VideoQuality::High, false), 60_000_000, "a ceiling");
        assert_eq!(VideoQuality::from_percent(90), VideoQuality::Medium, "the CLI's default gives the middle");
        assert_eq!(VideoQuality::from_percent(30), VideoQuality::Low);
        assert_eq!(VideoQuality::from_percent(100), VideoQuality::High);
    }

    #[test]
    fn a_long_gif_gets_fewer_frames_a_second_and_the_delays_do_not_drift() {
        assert_eq!(gif_fps(10, 20.0), 10.0);
        assert_eq!(gif_fps(10, 300.0), 2.0, "600 frames over five minutes");
        assert_eq!(gif_fps(10, 100_000.0), 1.0, "never below one");
        assert_eq!(gif_fps(10, 0.0), 10.0, "an unknown length keeps the asked rate");
        let total: u32 = (0..15).map(|k| gif_delay(k, 15.0) as u32).sum();
        assert_eq!(total, 100, "15 frames at 15 per second last exactly one second");
        assert_eq!(gif_delay(0, 10.0), 10);
    }

    #[test]
    fn a_job_survives_its_trip_through_the_helper_arguments() {
        let job = VideoJob {
            source: PathBuf::from(r"C:\a b\clip.mkv"),
            dest: PathBuf::from(r"C:\a b\clip.mp4"),
            target: VideoTarget::Mp4Hevc,
            options: VideoOptions { short_side: Some(720), quality: VideoQuality::High, fps: 15, gif_side: 640, at_secs: 12.5 },
        };
        assert_eq!(VideoJob::from_args(&job.to_args()), Some(job));
        let mut args = VideoJob {
            source: "a".into(),
            dest: "b".into(),
            target: VideoTarget::Gif,
            options: VideoOptions::default(),
        }
        .to_args();
        assert!(VideoJob::from_args(&args).is_some());
        args[2] = "docx".into();
        assert_eq!(VideoJob::from_args(&args), None, "a target it does not know");
        assert_eq!(VideoJob::from_args(&args[..3]), None, "too few");
    }

    #[test]
    fn the_real_frame_rate_comes_from_the_times_and_is_made_a_common_one() {
        // 30 pictures a second, out of order and rounded to milliseconds as an MKV has them
        let ts: Vec<i64> = [0, 33, 67, 100, 133, 167, 200, 233, 267, 300].iter().map(|ms| ms * 10_000).collect();
        let mut shuffled = ts.clone();
        shuffled.swap(2, 3);
        let r = rate_from_times(&shuffled).unwrap();
        assert!((r - 30.0).abs() < 0.5, "{r}");
        assert_eq!(nice_rate(r), (30, 1));
        assert_eq!(rate_from_times(&ts[..5]), None, "too few to tell");
        assert_eq!(rate_from_times(&[5; 10]), None, "times that do not move");
        assert_eq!(nice_rate(29.97), (30_000, 1001));
        assert_eq!(nice_rate(23.98), (24_000, 1001));
        assert_eq!(nice_rate(14.99), (15, 1));
        assert_eq!(nice_rate(37.2), (37, 1));
        assert_eq!(nice_rate(0.2), (1, 1));
    }

    #[test]
    fn a_reserved_name_is_never_one_that_exists() {
        let dir = std::env::temp_dir().join(format!("rf-video-reserve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let a = reserve_new(&dir, "clip.mp4").unwrap();
        let b = reserve_new(&dir, "clip.mp4").unwrap();
        assert_eq!(a.file_name().unwrap(), "clip.mp4");
        assert_eq!(b.file_name().unwrap(), "clip (2).mp4");
        assert_eq!(std::fs::metadata(&a).unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_gif_written_frame_by_frame_reads_back_with_its_delays() {
        use image::AnimationDecoder;
        let mut out = Vec::new();
        {
            let mut g = GifWriter::new(&mut out, 4, 2).unwrap();
            g.push(&mut [255u8, 0, 0, 255].repeat(8), 10).unwrap();
            g.push(&mut [0u8, 0, 255, 255].repeat(8), 20).unwrap();
            assert!(g.push(&mut [0u8; 12], 5).is_err(), "a frame of the wrong size");
            assert_eq!(g.frames(), 2);
            g.finish().unwrap();
        }
        let frames = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(out)).unwrap().into_frames().collect_frames().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].buffer().dimensions(), (4, 2));
        assert_eq!(frames[0].delay().numer_denom_ms(), (100, 1));
        assert_eq!(frames[1].delay().numer_denom_ms(), (200, 1));
        assert_eq!(frames[0].buffer().get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(frames[1].buffer().get_pixel(3, 1).0, [0, 0, 255, 255]);
    }

    #[test]
    fn a_picture_is_turned_clockwise_by_quarters() {
        // 2 wide, 1 high: A B
        let a = [1u8, 0, 0, 255];
        let b = [2u8, 0, 0, 255];
        let src: Vec<u8> = [a, b].concat();
        // a quarter turn clockwise stands it up: A on top, B below
        let (w, h, out) = rotate_rgba(&src, 2, 1, 90);
        assert_eq!((w, h), (1, 2));
        assert_eq!(out, [a, b].concat());
        let (w, h, out) = rotate_rgba(&src, 2, 1, 180);
        assert_eq!((w, h), (2, 1));
        assert_eq!(out, [b, a].concat());
        // three quarters: B on top, A below
        let (w, h, out) = rotate_rgba(&src, 2, 1, 270);
        assert_eq!((w, h), (1, 2));
        assert_eq!(out, [b, a].concat());
        assert_eq!(rotate_rgba(&src, 2, 1, 0).2, src);
        assert_eq!(rotate_rgba(&src, 2, 1, 360).2, src);
    }
}
