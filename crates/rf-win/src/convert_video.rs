//! The converter's video work on Windows: Media Foundation (the system's own Source Reader and Sink Writer, with its hardware
//! encoders when the PC has them) turns a video into MP4 (H.264, HEVC or AV1 with AAC), into its sound alone (M4A, MP3, WAV), into an
//! animated GIF or into one picture. Nothing outside Windows is used.
//!
//! WHERE IT RUNS. [`run`] is called by the helper process (`rustyfiles.exe --convert-video-helper`, see rf-app `convert_video`): a
//! driver or a decoder that crashes ends that process and the conversion fails, the file manager lives on. The file to write is
//! made (empty) by the caller; this code only fills it, and never picks a name.
//!
//! The two entry points of `mfreadwrite.dll` are looked up when first used (as `preview_host` does for `mfplat.dll`): linking them
//! would make every start of the program load the DLL.

use std::ffi::c_void;
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Once, OnceLock};

use anyhow::{Context, Result, anyhow, ensure};
use rf_convert::video::{self, GifWriter, VideoJob, VideoOptions, VideoTarget};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR};

/// What the work tells its caller.
pub trait Reporter {
    /// How far the work is (0 to 1). `false` asks the work to stop.
    fn progress(&mut self, done: f64) -> bool;
    /// Something that did not stop the work but the user should know (a sound that could not be taken along).
    fn note(&mut self, _what: &str) {}
}

/// The stop of a conversion the caller asked for.
#[derive(Debug)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("stopped")
    }
}

impl std::error::Error for Stopped {}

static START: Once = Once::new();

/// COM (multithreaded) on this thread and Media Foundation in this process. The latter once; it is never shut down (the process ends).
fn startup() {
    START.call_once(|| unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    });
    // an apartment of another kind that is there already is fine
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// mfreadwrite.dll, found when first used
// ---------------------------------------------------------------------------------------------------------------------------------

type CreateReader = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut *mut c_void) -> HRESULT;
type CreateWriter = unsafe extern "system" fn(PCWSTR, *mut c_void, *mut c_void, *mut *mut c_void) -> HRESULT;

fn readwrite_proc(name: &'static [u8]) -> Result<unsafe extern "system" fn() -> isize> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    static LIB: OnceLock<usize> = OnceLock::new();
    let lib = *LIB.get_or_init(|| unsafe { LoadLibraryW(w!("mfreadwrite.dll")).map_or(0, |h| h.0 as usize) });
    ensure!(lib != 0, "Media Foundation's reader and writer (mfreadwrite.dll) are not on this PC");
    let proc = unsafe { GetProcAddress(windows::Win32::Foundation::HMODULE(lib as *mut c_void), PCSTR(name.as_ptr())) };
    proc.ok_or_else(|| anyhow!("mfreadwrite.dll has no {}", String::from_utf8_lossy(&name[..name.len() - 1])))
}

fn attributes(n: u32) -> Result<IMFAttributes> {
    let mut a: Option<IMFAttributes> = None;
    unsafe { MFCreateAttributes(&mut a, n)? };
    a.ok_or_else(|| anyhow!("no attributes"))
}

fn create_reader(path: &Path, attrs: &IMFAttributes) -> Result<IMFSourceReader> {
    let f: CreateReader = unsafe { std::mem::transmute(readwrite_proc(b"MFCreateSourceReaderFromURL\0")?) };
    let url = HSTRING::from(path.as_os_str());
    let mut out: *mut c_void = std::ptr::null_mut();
    unsafe { f(PCWSTR(url.as_ptr()), attrs.as_raw(), &mut out).ok()? };
    ensure!(!out.is_null(), "no reader");
    Ok(unsafe { IMFSourceReader::from_raw(out) })
}

fn create_writer(path: &Path, attrs: &IMFAttributes) -> Result<IMFSinkWriter> {
    let f: CreateWriter = unsafe { std::mem::transmute(readwrite_proc(b"MFCreateSinkWriterFromURL\0")?) };
    let url = HSTRING::from(path.as_os_str());
    let mut out: *mut c_void = std::ptr::null_mut();
    unsafe { f(PCWSTR(url.as_ptr()), std::ptr::null_mut(), attrs.as_raw(), &mut out).ok()? };
    ensure!(!out.is_null(), "no writer");
    Ok(unsafe { IMFSinkWriter::from_raw(out) })
}

// ---------------------------------------------------------------------------------------------------------------------------------
// small helpers
// ---------------------------------------------------------------------------------------------------------------------------------

const ALL_STREAMS: u32 = 0xFFFF_FFFE;
const ANY_STREAM: u32 = 0xFFFF_FFFE;
const FLAG_ERROR: u32 = 0x1;
const FLAG_END_OF_STREAM: u32 = 0x2;
const FLAG_STREAM_TICK: u32 = 0x100;

fn pack(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | lo as u64
}

fn unpack(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

/// What a media type says about a video.
#[derive(Clone, Copy, Debug)]
struct VideoInfo {
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    /// Degrees the picture is to be turned clockwise to show upright (0 when not said).
    rotation: u32,
    /// The pixel's shape, as numerator and denominator (1:1 for square pixels).
    par: (u32, u32),
}

impl VideoInfo {
    fn fps(&self) -> f64 {
        self.fps_num as f64 / self.fps_den.max(1) as f64
    }

    /// The picture's size as it is SHOWN: a wide pixel (a DVD) makes the picture wider.
    fn shown(&self) -> (u32, u32) {
        let (n, d) = self.par;
        if n > d && d > 0 { ((self.width as u64 * n as u64 / d as u64) as u32, self.height) } else { (self.width, self.height) }
    }

    /// [`Self::shown`] turned the way the Source Reader gives the pictures: upright (a clip filmed sideways is taller than wide).
    fn upright(&self) -> (u32, u32) {
        let (w, h) = self.shown();
        if self.rotation == 90 || self.rotation == 270 { (h, w) } else { (w, h) }
    }
}

fn video_info(t: &IMFMediaType) -> Result<VideoInfo> {
    let (width, height) = unpack(unsafe { t.GetUINT64(&MF_MT_FRAME_SIZE) }.context("the video has no size")?);
    ensure!(width > 0 && height > 0, "the video has no size");
    let (mut fps_num, mut fps_den) = unpack(unsafe { t.GetUINT64(&MF_MT_FRAME_RATE) }.unwrap_or(0));
    if fps_num == 0 || fps_den == 0 {
        (fps_num, fps_den) = (30, 1);
    }
    let rotation = unsafe { t.GetUINT32(&MF_MT_VIDEO_ROTATION) }.unwrap_or(0) % 360;
    let par = unpack(unsafe { t.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO) }.unwrap_or(pack(1, 1)));
    Ok(VideoInfo { width, height, fps_num, fps_den, rotation, par })
}

/// Which stream of the reader is the first video and the first audio.
#[derive(Default, Clone, Copy)]
struct Streams {
    video: Option<u32>,
    audio: Option<u32>,
}

fn find_streams(reader: &IMFSourceReader) -> Streams {
    let mut s = Streams::default();
    for i in 0..64u32 {
        match unsafe { reader.GetNativeMediaType(i, 0) } {
            Ok(t) => {
                let major = unsafe { t.GetGUID(&MF_MT_MAJOR_TYPE) }.unwrap_or_default();
                if major == MFMediaType_Video && s.video.is_none() {
                    s.video = Some(i);
                } else if major == MFMediaType_Audio && s.audio.is_none() {
                    s.audio = Some(i);
                }
            }
            Err(e) if e.code() == MF_E_INVALIDSTREAMNUMBER => break,
            Err(_) => {}
        }
    }
    s
}

fn duration_100ns(reader: &IMFSourceReader) -> u64 {
    unsafe { reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) }
        .ok()
        .and_then(|v| u64::try_from(&v).ok())
        .unwrap_or(0)
}

/// Opens `source`. The reader does the colour conversion and the resizing itself (the "advanced video processing" of the Source
/// Reader), and keeps the decoders on the CPU: the samples come back as plain memory.
fn open(source: &Path) -> Result<(IMFSourceReader, Streams)> {
    startup();
    ensure!(source.is_file(), "{} is not a file", source.display());
    let attrs = attributes(4)?;
    unsafe {
        attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        attrs.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 1)?;
    }
    let reader = create_reader(source, &attrs).with_context(|| format!("Windows cannot open {} as a video", source.display()))?;
    let streams = find_streams(&reader);
    Ok((reader, streams))
}

/// Selects only the given streams of the reader.
fn select_only(reader: &IMFSourceReader, keep: &[u32]) -> Result<()> {
    unsafe {
        reader.SetStreamSelection(ALL_STREAMS, false)?;
        for &i in keep {
            reader.SetStreamSelection(i, true)?;
        }
    }
    Ok(())
}

/// A video type of `info`'s frame rate. The rate matters on the reader's side too: the Source Reader's video processor makes the
/// pictures come at the rate it is told, dropping the ones that are too many. So `info` must hold the rate they really come at.
fn video_type(subtype: &GUID, w: u32, h: u32, info: &VideoInfo) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(info.fps_num, info.fps_den))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        Ok(t)
    }
}

fn pcm_type(rate: u32, channels: u32) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, channels)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, channels * 2)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, rate * channels * 2)?;
        t.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        Ok(t)
    }
}

/// The sound of the stream as the reader is set to give it: 16-bit PCM, in a rate and a channel count the encoders take.
#[derive(Clone, Copy, Debug)]
struct Pcm {
    rate: u32,
    channels: u32,
}

/// Sets the reader's audio stream to PCM that the AAC and MP3 encoders take (44.1 or 48 kHz, mono or stereo), or to the stream's own
/// rate and channels when Windows refuses that. `Err`: the sound cannot be decoded at all.
fn setup_audio(reader: &IMFSourceReader, idx: u32, max_channels: u32) -> Result<Pcm> {
    let native = unsafe { reader.GetNativeMediaType(idx, 0)? };
    let n_rate = unsafe { native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(48_000).max(8_000);
    let n_ch = unsafe { native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(2).max(1);
    let rate = if n_rate == 44_100 || n_rate == 48_000 { n_rate } else { 48_000 };
    let channels = n_ch.min(max_channels);
    let mut last = None;
    for (r, c) in [(rate, channels), (n_rate, channels), (n_rate, n_ch)] {
        match unsafe { reader.SetCurrentMediaType(idx, None, &pcm_type(r, c)?) } {
            Ok(()) => {
                // (what the reader really gives)
                let cur = unsafe { reader.GetCurrentMediaType(idx)? };
                let rate = unsafe { cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND) }.unwrap_or(r);
                let channels = unsafe { cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.unwrap_or(c);
                return Ok(Pcm { rate, channels });
            }
            Err(e) => last = Some(e),
        }
    }
    Err(anyhow!("the sound of this video cannot be decoded by Windows: {}", last.map(|e| e.message()).unwrap_or_default()))
}

// ---------------------------------------------------------------------------------------------------------------------------------
// the entry point
// ---------------------------------------------------------------------------------------------------------------------------------

/// Does `job`: reads `job.source`, writes `job.dest` (an existing, empty file made by the caller). On an error the caller removes the
/// file. [`Stopped`] (downcast it) is the end the reporter asked for.
pub fn run(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    ensure!(job.source != job.dest, "a video cannot be converted onto itself");
    match job.target {
        VideoTarget::Mp4H264 | VideoTarget::Mp4Hevc | VideoTarget::Mp4Av1 => transcode(job, rep),
        VideoTarget::M4a | VideoTarget::Mp3 => audio_encode(job, rep),
        VideoTarget::Wav => audio_wav(job, rep),
        VideoTarget::Gif => gif(job, rep),
        VideoTarget::FramePng | VideoTarget::FrameJpeg => frame(job, rep),
        VideoTarget::MovProresProxy
        | VideoTarget::MovProresLt
        | VideoTarget::MovProres422
        | VideoTarget::MovProresHq
        | VideoTarget::MovProres4444 => anyhow::bail!("ProRes targets are encoded via FFmpeg"),
    }
}

fn check(rep: &mut dyn Reporter, done: f64) -> Result<()> {
    if rep.progress(done.clamp(0.0, 1.0)) { Ok(()) } else { Err(Stopped.into()) }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// the loop that carries samples from the reader to the writer
// ---------------------------------------------------------------------------------------------------------------------------------

struct Lane {
    reader_idx: u32,
    sink_idx: u32,
    video: bool,
    ended: bool,
}

fn pump(reader: &IMFSourceReader, writer: &IMFSinkWriter, lanes: &mut [Lane], duration: u64, rep: &mut dyn Reporter) -> Result<()> {
    while lanes.iter().any(|l| !l.ended) {
        let (mut actual, mut flags, mut ts) = (0u32, 0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        unsafe { reader.ReadSample(ANY_STREAM, 0, Some(&mut actual), Some(&mut flags), Some(&mut ts), Some(&mut sample))? };
        ensure!(flags & FLAG_ERROR == 0, "Windows could not read the video to its end");
        let Some(lane) = lanes.iter_mut().find(|l| l.reader_idx == actual) else {
            // (a stream that was not asked for: nothing to do, and no sample to keep)
            continue;
        };
        if flags & FLAG_END_OF_STREAM != 0 {
            lane.ended = true;
            unsafe { writer.NotifyEndOfSegment(lane.sink_idx)? };
            continue;
        }
        if flags & FLAG_STREAM_TICK != 0 {
            unsafe { writer.SendStreamTick(lane.sink_idx, ts)? };
        }
        if let Some(s) = sample {
            unsafe { writer.WriteSample(lane.sink_idx, &s).context("Windows' encoder refused a picture or a piece of sound")? };
            if lane.video || lanes.len() == 1 {
                if duration > 0 {
                    check(rep, ts.max(0) as f64 / duration as f64 * 0.98)?;
                } else {
                    check(rep, 0.0)?;
                }
            }
        }
    }
    Ok(())
}

fn finish(writer: &IMFSinkWriter, rep: &mut dyn Reporter) -> Result<()> {
    check(rep, 0.98)?;
    unsafe { writer.Finalize().context("Windows could not finish the file")? };
    check(rep, 1.0)
}

fn writer_attributes(container: &GUID, hardware: bool) -> Result<IMFAttributes> {
    let a = attributes(4)?;
    unsafe {
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, container)?;
        // the graphics card's encoder when there is one (the Sink Writer picks a software one itself otherwise)
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware as u32)?;
        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
    }
    Ok(a)
}

// ---------------------------------------------------------------------------------------------------------------------------------
// video to MP4
// ---------------------------------------------------------------------------------------------------------------------------------

fn transcode(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    let hevc = job.target == VideoTarget::Mp4Hevc;
    let av1 = job.target == VideoTarget::Mp4Av1;
    let (reader, streams) = open(&job.source)?;
    let vidx = streams.video.ok_or_else(|| anyhow!("this file has no picture"))?;
    let native = unsafe { reader.GetNativeMediaType(vidx, 0)? };
    let info = real_rate(&job.source, video_info(&native)?);
    let duration = duration_100ns(&reader);
    let (sw, sh) = info.upright();
    let (w, h) = video::fit_short_side(sw, sh, job.options.short_side);
    let fps = info.fps();

    // the sound: taken along when Windows can decode it, said when not
    let mut audio = None;
    if let Some(aidx) = streams.audio {
        match select_only(&reader, &[vidx, aidx]).and_then(|_| setup_audio(&reader, aidx, 2)) {
            Ok(pcm) => audio = Some((aidx, pcm)),
            Err(e) => rep.note(&format!("the video is made without its sound: {e:#}")),
        }
    }
    if audio.is_none() {
        select_only(&reader, &[vidx])?;
    }
    unsafe { reader.SetCurrentMediaType(vidx, None, &video_type(&MFVideoFormat_NV12, w, h, &info)?) }
        .context("Windows cannot change this video's size and colours for the encoder")?;

    let writer = create_writer(&job.dest, &writer_attributes(&MFTranscodeContainerType_MPEG4, true)?)?;
    let share = if av1 {
        video::AV1_SHARE
    } else if hevc {
        video::HEVC_SHARE
    } else {
        1.0
    };
    let bitrate = video::video_bitrate_share(w, h, fps, job.options.quality, share);
    let mut lanes = Vec::new();
    unsafe {
        let out = video_type(if av1 { &MFVideoFormat_AV1 } else if hevc { &MFVideoFormat_HEVC } else { &MFVideoFormat_H264 }, w, h, &info)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
        if !hevc && !av1 {
            // (High profile: what a phone or a TV plays, and what the encoders do best)
            out.SetUINT32(&MF_MT_MPEG2_PROFILE, 100)?;
        }
        let sink_v = writer.AddStream(&out)?;
        writer
            .SetInputMediaType(sink_v, &video_type(&MFVideoFormat_NV12, w, h, &info)?, None)
            .with_context(|| if av1 { "this PC's AV1 encoder does not take this video" } else if hevc { "this PC's HEVC encoder does not take this video" } else { "Windows' H.264 encoder does not take this video" })?;
        lanes.push(Lane { reader_idx: vidx, sink_idx: sink_v, video: true, ended: false });
        if let Some((aidx, pcm)) = audio {
            let sink_a = writer.AddStream(&aac_type(pcm, job.options.quality)?)?;
            writer.SetInputMediaType(sink_a, &pcm_type(pcm.rate, pcm.channels)?, None).context("Windows' AAC encoder does not take this sound")?;
            lanes.push(Lane { reader_idx: aidx, sink_idx: sink_a, video: false, ended: false });
        }
        writer.BeginWriting().context("Windows' encoder would not start")?;
    }
    check(rep, 0.0)?;
    pump(&reader, &writer, &mut lanes, duration, rep)?;
    finish(&writer, rep)
}

/// `info` with the frame rate the pictures really come at, when the file's own statement is far from it (see
/// `rf_convert::video::rate_from_times`: an MKV through Windows' source says 15 for a 30 pictures-a-second video, and the reader and
/// the encoder then drop every other picture to meet the 15).
fn real_rate(source: &Path, mut info: VideoInfo) -> VideoInfo {
    if let Some(real) = measure_rate(source) {
        if (real - info.fps()).abs() > info.fps() * 0.03 {
            (info.fps_num, info.fps_den) = video::nice_rate(real);
        }
    }
    info
}

/// The times of the first 24 pictures of the video, looked at through a reader of its own, as a frame rate.
fn measure_rate(source: &Path) -> Option<f64> {
    let (reader, streams) = open(source).ok()?;
    let vidx = streams.video?;
    select_only(&reader, &[vidx]).ok()?;
    let mut times = Vec::new();
    while times.len() < 24 {
        let (mut flags, mut ts) = (0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        unsafe { reader.ReadSample(vidx, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)) }.ok()?;
        if flags & (FLAG_ERROR | FLAG_END_OF_STREAM) != 0 {
            break;
        }
        if sample.is_some() {
            times.push(ts);
        }
    }
    video::rate_from_times(&times)
}

fn aac_type(pcm: Pcm, quality: video::VideoQuality) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.rate)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, pcm.channels)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, video::aac_bytes_per_sec(quality))?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
        t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        t.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        Ok(t)
    }
}

fn mp3_type(pcm: Pcm, quality: video::VideoQuality) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_MP3)?;
        // (measured on Windows 11: the encoder refuses the type when it says bits a sample, and takes 128 kbit/s at most for mono)
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, pcm.rate)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, pcm.channels)?;
        let bytes = video::mp3_bytes_per_sec(quality);
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, if pcm.channels == 1 { bytes.min(16_000) } else { bytes })?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
        Ok(t)
    }
}

// ---------------------------------------------------------------------------------------------------------------------------------
// the sound alone
// ---------------------------------------------------------------------------------------------------------------------------------

fn audio_encode(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    let mp3 = job.target == VideoTarget::Mp3;
    // (Windows 11 ships no MP3 encoder; the menu leaves MP3 out there, and a command line is told why)
    ensure!(!mp3 || encoder_listed(MFT_CATEGORY_AUDIO_ENCODER, MFMediaType_Audio, MFAudioFormat_MP3), "this PC's Windows has no MP3 encoder: convert to m4a or wav instead");
    let (reader, streams) = open(&job.source)?;
    let aidx = streams.audio.ok_or_else(|| anyhow!("this video has no sound"))?;
    let duration = duration_100ns(&reader);
    select_only(&reader, &[aidx])?;
    let pcm = setup_audio(&reader, aidx, 2)?;
    let container = if mp3 { MFTranscodeContainerType_MP3 } else { MFTranscodeContainerType_MPEG4 };
    // (an encoder for sound only is a CPU one)
    let writer = create_writer(&job.dest, &writer_attributes(&container, false)?)?;
    let sink = unsafe {
        let out = if mp3 { mp3_type(pcm, job.options.quality)? } else { aac_type(pcm, job.options.quality)? };
        let sink = writer.AddStream(&out)?;
        writer
            .SetInputMediaType(sink, &pcm_type(pcm.rate, pcm.channels)?, None)
            .with_context(|| if mp3 { "Windows' MP3 encoder does not take this sound" } else { "Windows' AAC encoder does not take this sound" })?;
        writer.BeginWriting().context("Windows' encoder would not start")?;
        sink
    };
    check(rep, 0.0)?;
    let mut lanes = [Lane { reader_idx: aidx, sink_idx: sink, video: false, ended: false }];
    pump(&reader, &writer, &mut lanes, duration, rep)?;
    finish(&writer, rep)
}

/// The sound as a WAV file of 16-bit PCM, written by us (Windows has no WAV writer in the Sink Writer's reach, and the format is a
/// header and the samples).
fn audio_wav(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    let (reader, streams) = open(&job.source)?;
    let aidx = streams.audio.ok_or_else(|| anyhow!("this video has no sound"))?;
    let duration = duration_100ns(&reader);
    select_only(&reader, &[aidx])?;
    let pcm = setup_audio(&reader, aidx, 2)?;
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(&job.dest)?;
    let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
    out.write_all(&wav_header(pcm.rate, pcm.channels, 0))?;
    let mut bytes: u64 = 0;
    check(rep, 0.0)?;
    loop {
        let (mut flags, mut ts) = (0u32, 0i64);
        let mut sample: Option<IMFSample> = None;
        unsafe { reader.ReadSample(aidx, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))? };
        ensure!(flags & FLAG_ERROR == 0, "Windows could not read the sound to its end");
        if let Some(s) = sample {
            let buf = unsafe { s.ConvertToContiguousBuffer()? };
            let (mut p, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
            unsafe { buf.Lock(&mut p, None, Some(&mut len))? };
            let r = if p.is_null() { Ok(()) } else { out.write_all(unsafe { std::slice::from_raw_parts(p, len as usize) }) };
            unsafe { buf.Unlock()? };
            r?;
            bytes += len as u64;
            // (a WAV file counts its data in 32 bits)
            ensure!(bytes < u32::MAX as u64 - 64, "the sound is too long for a WAV file (4 GB)");
            if duration > 0 {
                check(rep, ts.max(0) as f64 / duration as f64 * 0.98)?;
            }
        }
        if flags & FLAG_END_OF_STREAM != 0 {
            break;
        }
    }
    out.flush()?;
    let mut file = out.into_inner().map_err(|e| e.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(&wav_header(pcm.rate, pcm.channels, bytes as u32))?;
    file.flush()?;
    check(rep, 1.0)
}

/// The 44 bytes that begin a WAV file of 16-bit PCM holding `data` bytes of samples.
pub fn wav_header(rate: u32, channels: u32, data: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    let block = (channels * 2) as u16;
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data.saturating_add(36).to_le_bytes());
    h[8..16].copy_from_slice(b"WAVEfmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes());
    h[22..24].copy_from_slice(&(channels as u16).to_le_bytes());
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * block as u32).to_le_bytes());
    h[32..34].copy_from_slice(&block.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

// ---------------------------------------------------------------------------------------------------------------------------------
// pictures out of the video: one frame, and the animated GIF
// ---------------------------------------------------------------------------------------------------------------------------------

/// A reader that gives the video's frames as RGB32 at `w` x `h` (what the Source Reader makes of them), and how to take them apart.
struct Frames {
    reader: IMFSourceReader,
    vidx: u32,
    info: VideoInfo,
    duration: u64,
    width: u32,
    height: u32,
    /// Whether the rows are stored bottom-up (the way RGB is by default in Media Foundation).
    bottom_up: bool,
}

/// `size` decides the picture's size from the shown size of the video.
fn open_frames(source: &Path, size: impl Fn(u32, u32) -> (u32, u32)) -> Result<Frames> {
    let (reader, streams) = open(source)?;
    let vidx = streams.video.ok_or_else(|| anyhow!("this file has no picture"))?;
    let info = real_rate(source, video_info(&unsafe { reader.GetNativeMediaType(vidx, 0)? })?);
    let duration = duration_100ns(&reader);
    select_only(&reader, &[vidx])?;
    let (sw, sh) = info.upright();
    // (Measured on Windows 11 with a clip carrying a 90 degree "turn it upright" note: the Source Reader's video processor turns the
    // pictures upright by itself, so the size asked for is the upright one and nothing is turned here or noted again in an MP4.)
    let (w, h) = size(sw, sh);
    unsafe { reader.SetCurrentMediaType(vidx, None, &video_type(&MFVideoFormat_RGB32, w, h, &info)?) }
        .context("Windows cannot give this video's pictures as colours")?;
    let cur = unsafe { reader.GetCurrentMediaType(vidx)? };
    let (width, height) = unpack(unsafe { cur.GetUINT64(&MF_MT_FRAME_SIZE) }.unwrap_or(pack(w, h)));
    // (measured on Windows 11 with a picture that has a clock in its top corner: the reader's RGB32 comes top-down and says no stride;
    // it is bottom-up only when it says a negative one)
    let bottom_up = unsafe { cur.GetUINT32(&MF_MT_DEFAULT_STRIDE) }.is_ok_and(|s| (s as i32) < 0);
    Ok(Frames { reader, vidx, info, duration, width, height, bottom_up })
}

impl Frames {
    /// The sample's picture as upright RGBA: `(width, height, pixels)`.
    fn rgba(&self, sample: &IMFSample) -> Result<(u32, u32, Vec<u8>)> {
        let (w, h) = (self.width as usize, self.height as usize);
        let buf = unsafe { sample.ConvertToContiguousBuffer()? };
        let (mut p, mut len) = (std::ptr::null_mut::<u8>(), 0u32);
        unsafe { buf.Lock(&mut p, None, Some(&mut len))? };
        let result = (|| {
            ensure!(!p.is_null() && len as usize >= w * h * 4, "a picture of the video came back too short");
            let src = unsafe { std::slice::from_raw_parts(p, w * h * 4) };
            let mut out = vec![0u8; w * h * 4];
            for y in 0..h {
                let from = if self.bottom_up { h - 1 - y } else { y };
                let (s, d) = (&src[from * w * 4..(from + 1) * w * 4], &mut out[y * w * 4..(y + 1) * w * 4]);
                for (sp, dp) in s.chunks_exact(4).zip(d.chunks_exact_mut(4)) {
                    // (BGRX to RGBA, solid)
                    dp.copy_from_slice(&[sp[2], sp[1], sp[0], 255]);
                }
            }
            Ok(out)
        })();
        unsafe { buf.Unlock()? };
        let pixels = result?;
        Ok((self.width, self.height, pixels))
    }

    /// The next sample of the video: `(time, sample)`, `None` at its end.
    fn next(&self) -> Result<Option<(i64, IMFSample)>> {
        loop {
            let (mut flags, mut ts) = (0u32, 0i64);
            let mut sample: Option<IMFSample> = None;
            unsafe { self.reader.ReadSample(self.vidx, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample))? };
            ensure!(flags & FLAG_ERROR == 0, "Windows could not read the video");
            if let Some(s) = sample {
                return Ok(Some((ts, s)));
            }
            if flags & FLAG_END_OF_STREAM != 0 {
                return Ok(None);
            }
        }
    }
}

fn frame(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    let limit = job.options.short_side;
    // (the picture keeps the video's own size unless a size was asked for: no evening-out for a still)
    let frames = open_frames(&job.source, |w, h| match limit {
        Some(l) if l >= 2 && l < w.min(h) => video::fit_short_side(w, h, limit),
        _ => (w, h),
    })?;
    check(rep, 0.0)?;
    let target = (job.options.at_secs.max(0.0) * 1e7) as i64;
    // a time past the end gives the last picture
    let target = if frames.duration > 0 { target.min(frames.duration as i64) } else { target };
    if target > 0 {
        // (the reader goes to the key picture before the time; the loop below reads on to the time)
        let pos = PROPVARIANT::from(target);
        unsafe { frames.reader.SetCurrentPosition(&GUID::zeroed(), &pos)? };
    }
    let mut last = None;
    let mut found = None;
    // (a long GOP takes some hundreds of pictures from its key picture; this stops a file that never ends)
    for _ in 0..50_000 {
        match frames.next()? {
            Some((ts, s)) => {
                if ts >= target.saturating_sub(10_000) {
                    found = Some(s);
                    break;
                }
                last = Some(s);
            }
            None => break,
        }
    }
    let sample = found.or(last).ok_or_else(|| anyhow!("the video has no picture at that time"))?;
    check(rep, 0.5)?;
    let (w, h, rgba) = frames.rgba(&sample)?;
    let format = if job.target == VideoTarget::FrameJpeg { rf_convert::PictureFormat::Jpeg } else { rf_convert::PictureFormat::Png };
    let options = rf_convert::PictureOptions { quality: job.options.quality.jpeg_quality(), max_side: None, ..Default::default() };
    let bytes = rf_convert::encode_picture(rf_convert::Picture { width: w, height: h, rgba: &rgba }, format, &options)?;
    std::fs::write(&job.dest, bytes)?;
    check(rep, 1.0)
}

fn gif(job: &VideoJob, rep: &mut dyn Reporter) -> Result<()> {
    let side = job.options.gif_side;
    let frames = open_frames(&job.source, |w, h| video::fit_long_side(w, h, side))?;
    let secs = frames.duration as f64 / 1e7;
    let fps = video::gif_fps(job.options.fps, secs);
    let step = 1e7 / fps;
    let (w, h) = (frames.width, frames.height);
    let file = std::fs::OpenOptions::new().write(true).truncate(true).open(&job.dest)?;
    let mut gif = GifWriter::new(std::io::BufWriter::new(file), w, h)?;
    check(rep, 0.0)?;
    let mut base: Option<i64> = None;
    let mut next_cell = 0u64;
    // the frame waiting for the next one, to know how long it is shown: (its cell, pixels)
    let mut pending: Option<(u64, Vec<u8>)> = None;
    let cs = |n: u64| (100.0 * n as f64 / fps).round() as u64;
    while let Some((ts, sample)) = frames.next()? {
        let base = *base.get_or_insert(ts);
        let cell = ((ts - base).max(0) as f64 / step).floor() as u64;
        if cell < next_cell {
            continue;
        }
        let (fw, fh, pixels) = frames.rgba(&sample)?;
        ensure!((fw, fh) == (w, h), "the video changed its size in the middle");
        if let Some((prev_cell, mut prev)) = pending.take() {
            gif.push(&mut prev, (cs(cell) - cs(prev_cell)).clamp(2, 65_535) as u16)?;
        }
        pending = Some((cell, pixels));
        next_cell = cell + 1;
        if frames.duration > 0 {
            check(rep, (ts - base) as f64 / frames.duration as f64 * 0.98)?;
        }
    }
    if let Some((cell, mut last)) = pending {
        gif.push(&mut last, video::gif_delay(cell, fps))?;
    }
    ensure!(gif.frames() > 0, "the video has no pictures");
    let mut out = gif.finish()?;
    out.flush()?;
    check(rep, 1.0)
}

// ---------------------------------------------------------------------------------------------------------------------------------
// what this PC can encode
// ---------------------------------------------------------------------------------------------------------------------------------

/// Whether Windows lists an encoder of `category` for `subtype` on this PC.
fn encoder_listed(category: GUID, major: GUID, subtype: GUID) -> bool {
    startup();
    let output = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: subtype };
    let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_SYNCMFT.0 | MFT_ENUM_FLAG_ASYNCMFT.0 | MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_LOCALMFT.0);
    let mut list: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut n = 0u32;
    let ok = unsafe { MFTEnumEx(category, flags, None, Some(&output), &mut list, &mut n) }.is_ok();
    if !list.is_null() {
        // (each entry is ours to release; taking it out drops it)
        for i in 0..n as usize {
            drop(unsafe { std::ptr::read(list.add(i)) });
        }
        unsafe { CoTaskMemFree(Some(list as *const c_void)) };
    }
    ok && n > 0
}

/// The encoders this PC has that not every PC has: HEVC video (the graphics card's, or the HEVC Video Extensions'), AV1 video (a recent
/// graphics card's) and MP3 sound.
/// Asks the system (some tens of milliseconds the first time): call it off the interface thread, or use [`encoders_cached`].
pub fn encoders() -> rf_convert::Encoders {
    rf_convert::Encoders {
        hevc: encoder_listed(MFT_CATEGORY_VIDEO_ENCODER, MFMediaType_Video, MFVideoFormat_HEVC),
        av1: encoder_listed(MFT_CATEGORY_VIDEO_ENCODER, MFMediaType_Video, MFVideoFormat_AV1),
        mp3: encoder_listed(MFT_CATEGORY_AUDIO_ENCODER, MFMediaType_Audio, MFAudioFormat_MP3),
    }
}

/// [`encoders`] without waiting: the answer once known, none until then (the first call starts the asking on a thread of its own, so
/// a menu that is built at once shows no HEVC, AV1 or MP3 entry the very first time, and one built a moment later does).
pub fn encoders_cached() -> rf_convert::Encoders {
    static ANSWER: OnceLock<rf_convert::Encoders> = OnceLock::new();
    static ASKED: Once = Once::new();
    if let Some(a) = ANSWER.get() {
        return *a;
    }
    ASKED.call_once(|| {
        let _ = std::thread::Builder::new().name("rf-encoder-probe".into()).spawn(|| {
            let _ = ANSWER.set(encoders());
        });
    });
    rf_convert::Encoders::default()
}

/// For the app's tests and probes: the options a plain click uses.
pub fn default_options() -> VideoOptions {
    VideoOptions::default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wav_header_counts_its_bytes() {
        let h = wav_header(48_000, 2, 1000);
        assert_eq!(&h[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(h[4..8].try_into().unwrap()), 1036);
        assert_eq!(u32::from_le_bytes(h[24..28].try_into().unwrap()), 48_000);
        assert_eq!(u32::from_le_bytes(h[28..32].try_into().unwrap()), 192_000, "bytes a second");
        assert_eq!(u16::from_le_bytes(h[32..34].try_into().unwrap()), 4, "bytes a sample frame");
        assert_eq!(u32::from_le_bytes(h[40..44].try_into().unwrap()), 1000);
    }

    #[test]
    fn the_pcs_encoders_are_listed() {
        let e = encoders();
        println!("encoders on this PC: {e:?}");
    }

    #[test]
    fn a_size_packs_and_unpacks() {
        assert_eq!(unpack(pack(1920, 1080)), (1920, 1080));
        let info = VideoInfo { width: 720, height: 480, fps_num: 30000, fps_den: 1001, rotation: 0, par: (32, 27) };
        assert_eq!(info.shown(), (853, 480), "a DVD's wide pixels make the shown picture wider");
        assert!((info.fps() - 29.97).abs() < 0.01);
    }

    /// A live probe, off unless `RF_VIDEO_SAMPLES` names a folder of videos: every one is converted to every target into
    /// `RF_VIDEO_OUT` (a folder of its own), and what happened is printed (`--nocapture`).
    #[test]
    fn live_probe_on_a_folder_of_samples() {
        let (Some(src), Some(out)) = (std::env::var_os("RF_VIDEO_SAMPLES"), std::env::var_os("RF_VIDEO_OUT")) else { return };
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).unwrap();
        struct Print;
        impl Reporter for Print {
            fn progress(&mut self, _: f64) -> bool {
                true
            }
            fn note(&mut self, what: &str) {
                println!("  note: {what}");
            }
        }
        let only = std::env::var("RF_VIDEO_TARGETS").unwrap_or_default();
        let mut failures = 0;
        for entry in std::fs::read_dir(src).unwrap().flatten() {
            let path = entry.path();
            if !rf_convert::is_video(&rf_convert::ext_of(&path)) {
                continue;
            }
            for target in VideoTarget::ALL {
                if !only.is_empty() && !only.split(',').any(|k| k == target.key()) {
                    continue;
                }
                let dest = rf_convert::video::reserve_new(&out, &format!("{}.{}", path.file_name().unwrap().to_string_lossy(), target.ext())).unwrap();
                let opts = VideoOptions { at_secs: 1.0, ..VideoOptions::default() };
                let t0 = std::time::Instant::now();
                let r = run(&VideoJob { source: path.clone(), dest: dest.clone(), target, options: opts }, &mut Print);
                match r {
                    Ok(()) => println!("OK   {} -> {} ({} bytes, {:?})", path.display(), dest.display(), std::fs::metadata(&dest).map_or(0, |m| m.len()), t0.elapsed()),
                    Err(e) => {
                        failures += 1;
                        println!("FAIL {} as {:?}: {e:#}", path.display(), target);
                        let _ = std::fs::remove_file(&dest);
                    }
                }
            }
        }
        println!("{failures} failures");
    }

    /// A file that is no video gives an error and never a panic or a hang.
    #[test]
    fn a_file_that_is_no_video_is_an_error() {
        let dir = std::env::temp_dir().join(format!("rf-convert-video-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("broken.mp4"), dir.join("out.mp4"));
        std::fs::write(&src, b"this is not a movie").unwrap();
        std::fs::write(&dst, b"").unwrap();
        struct Quiet;
        impl Reporter for Quiet {
            fn progress(&mut self, _: f64) -> bool {
                true
            }
        }
        let job = VideoJob { source: src, dest: dst, target: VideoTarget::Mp4H264, options: VideoOptions::default() };
        assert!(run(&job, &mut Quiet).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
