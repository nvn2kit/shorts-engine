//! Build and run FFmpeg and FFprobe commands.
//!
//! `std::process::Command` starts another program without a shell. Each
//! argument is its own list item, so a path with spaces stays one argument.
//! This module does not choose scene order, output paths, or encode profiles.

use std::ffi::OsString;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

pub(crate) const FFMPEG: &str = "ffmpeg";
pub(crate) const FFPROBE: &str = "ffprobe";

/// Video measurements read from ffprobe.
#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub width: u32,
    pub height: u32,
    pub duration_seconds: f64,
    /// Video stream duration. Falls back to `duration_seconds` when the stream
    /// does not report one. This is the timeline audio and subtitles follow.
    pub video_duration_seconds: f64,
    pub frame_rate: FrameRate,
    pub video_codec: String,
    pub has_audio: bool,
    pub audio_codec: Option<String>,
    pub audio_duration_seconds: Option<f64>,
}

/// A frame rate stored as the fraction ffprobe reports, such as `30/1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    pub numerator: u32,
    pub denominator: u32,
}

impl FrameRate {
    pub fn as_fps(self) -> f64 {
        if self.denominator == 0 {
            0.0
        } else {
            f64::from(self.numerator) / f64::from(self.denominator)
        }
    }
}

/// Encode settings chosen by the renderer. FFmpeg only receives the numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VideoSpec {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub video_bitrate: String,
    pub audio_bitrate: String,
    pub preset: String,
}

/// Arguments for `ffprobe -print_format json`.
///
/// FFprobe does not accept `-nostdin`. The runner closes stdin instead.
pub(crate) fn probe_args(input: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    push_str(
        &mut args,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ],
    );
    args.push(input.as_os_str().to_os_string());
    args
}

/// Length of the normalized clip, rounded to a whole number of output frames.
///
/// The concat demuxer needs every segment's video and audio to cover the same
/// interval. Rounding keeps 30 fps clips on frame boundaries.
pub(crate) fn aligned_duration(seconds: f64, fps: u32) -> String {
    let frames = (seconds * f64::from(fps)).round().max(1.0);
    format!("{:.6}", frames / f64::from(fps))
}

/// Arguments that normalize one scene to the requested frame.
///
/// `-n` tells FFmpeg to fail if the output file already exists. Callers pass
/// a new file in the working directory, so this does not touch a finished render.
///
/// `tpad` holds the last frame so frame-rate conversion cannot end the video
/// early. `-t` then cuts video and audio to that same duration. `-shortest`
/// does not do this reliably for generated silence, and a longer audio track
/// makes the joined file report the wrong duration and frame rate.
pub(crate) fn normalize_args(
    input: &Path,
    output: &Path,
    spec: &VideoSpec,
    source_has_audio: bool,
    duration_seconds: f64,
) -> Vec<OsString> {
    let duration = aligned_duration(duration_seconds, spec.fps);
    let filter = format!(
        "scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:color=black,fps={fps},setsar=1,tpad=stop_mode=clone:stop=-1",
        w = spec.width,
        h = spec.height,
        fps = spec.fps,
    );
    let fps = spec.fps.to_string();
    let mut args = Vec::new();
    push_str(
        &mut args,
        &["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"],
    );
    args.push(input.as_os_str().to_os_string());
    if !source_has_audio {
        // Concatenation needs every segment to have an audio stream.
        let silence = format!("anullsrc=r=48000:cl=stereo:d={duration}");
        push_str(&mut args, &["-f", "lavfi", "-i"]);
        args.push(silence.into());
    }
    push_str(&mut args, &["-vf"]);
    args.push(filter.into());
    if source_has_audio {
        push_str(&mut args, &["-map", "0:v:0", "-map", "0:a:0"]);
    } else {
        push_str(&mut args, &["-map", "0:v:0", "-map", "1:a:0"]);
    }
    push_str(&mut args, &["-t", duration.as_str()]);
    push_str(
        &mut args,
        &[
            "-c:v",
            "libx264",
            "-preset",
            spec.preset.as_str(),
            "-b:v",
            spec.video_bitrate.as_str(),
            "-pix_fmt",
            "yuv420p",
            "-r",
            fps.as_str(),
            "-c:a",
            "aac",
            "-ar",
            "48000",
            "-ac",
            "2",
            "-b:a",
            spec.audio_bitrate.as_str(),
            "-movflags",
            "+faststart",
        ],
    );
    args.push(output.as_os_str().to_os_string());
    args
}

/// Arguments that copy already-normalized segments into one MP4.
pub(crate) fn concat_args(list_file: &Path, output: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    push_str(
        &mut args,
        &[
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-n",
            "-f",
            "concat",
            "-safe",
            "0",
            "-i",
        ],
    );
    args.push(list_file.as_os_str().to_os_string());
    push_str(&mut args, &["-c", "copy", "-movflags", "+faststart"]);
    args.push(output.as_os_str().to_os_string());
    args
}

/// Concat-demuxer list.
///
/// FFmpeg reads this file itself. Quoting an argument to `Command` does not
/// escape paths written here. Inside single quotes, `av_get_token` treats
/// backslashes as literal characters, so separators and `\` in a file name
/// must be preserved. A single quote is closed, escaped, and reopened (`'\''`).
pub(crate) fn concat_list(paths: &[impl AsRef<Path>]) -> String {
    let mut list = String::new();
    for path in paths {
        let text = path.as_ref().to_string_lossy();
        let escaped = text.replace('\'', r"'\''");
        list.push_str("file '");
        list.push_str(&escaped);
        list.push_str("'\n");
    }
    list
}

pub(crate) fn format_command(program: &str, args: &[OsString]) -> String {
    let mut parts = Vec::with_capacity(args.len() + 1);
    parts.push(program.to_string());
    for arg in args {
        let text = arg.to_string_lossy();
        if text.contains(char::is_whitespace) {
            parts.push(format!("\"{text}\""));
        } else {
            parts.push(text.into_owned());
        }
    }
    parts.join(" ")
}

/// Run a tool. On failure, the returned error includes the tool's stderr.
pub(crate) fn run(program: &str, args: &[OsString]) -> Result<()> {
    let output = execute(program, args)?;
    ensure_success(program, &output)
}

/// Probe one media file and return its video measurements.
pub(crate) fn probe_file(path: &Path) -> Result<MediaInfo> {
    let args = probe_args(path);
    let output = execute(FFPROBE, &args)?;
    ensure_success(FFPROBE, &output)?;
    let stdout = String::from_utf8(output.stdout)
        .with_context(|| format!("ffprobe output for {} is not UTF-8", path.display()))?;
    parse_probe_json(&stdout)
        .with_context(|| format!("could not read media info for {}", path.display()))
}

pub(crate) fn parse_probe_json(json: &str) -> Result<MediaInfo> {
    let document: ProbeDocument =
        serde_json::from_str(json).context("ffprobe did not return the expected JSON")?;
    let video = document
        .streams
        .iter()
        .find(|stream| {
            stream.codec_type.as_deref() == Some("video") && stream.disposition.attached_pic == 0
        })
        .context("no video stream found")?;
    let width = video.width.context("video stream has no width")?;
    let height = video.height.context("video stream has no height")?;
    let video_codec = video
        .codec_name
        .clone()
        .context("video stream has no codec name")?;
    let frame_rate = usable_rate(&video.avg_frame_rate)
        .or_else(|| usable_rate(&video.r_frame_rate))
        .context("video stream has no usable frame rate")?;
    let duration_raw = document
        .format
        .as_ref()
        .and_then(|format| format.duration.as_deref())
        .or(video.duration.as_deref())
        .context("media file has no duration")?;
    let duration_seconds = parse_duration(duration_raw)?;
    let video_duration_seconds = video
        .duration
        .as_deref()
        .and_then(|raw| parse_duration(raw).ok())
        .unwrap_or(duration_seconds);
    let audio = document
        .streams
        .iter()
        .find(|stream| stream.codec_type.as_deref() == Some("audio"));
    let has_audio = audio.is_some();
    let audio_codec = audio.and_then(|stream| stream.codec_name.clone());
    let audio_duration_seconds = audio
        .and_then(|stream| stream.duration.as_deref())
        .and_then(|raw| parse_duration(raw).ok());

    Ok(MediaInfo {
        width,
        height,
        duration_seconds,
        video_duration_seconds,
        frame_rate,
        video_codec,
        has_audio,
        audio_codec,
        audio_duration_seconds,
    })
}

/// Duration of any media file, including audio that has no video stream.
pub(crate) fn probe_duration(path: &Path) -> Result<f64> {
    let output = execute(FFPROBE, &probe_args(path))?;
    ensure_success(FFPROBE, &output)?;
    let stdout = String::from_utf8(output.stdout)
        .with_context(|| format!("ffprobe output for {} is not UTF-8", path.display()))?;
    parse_media_duration(&stdout)
        .with_context(|| format!("could not read duration for {}", path.display()))
}

/// Container and stream details for quality checks.
///
/// Unlike `MediaInfo`, this stays available when a file has no video stream
/// so QC can report that missing stream instead of hiding it behind an error.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawProbe {
    pub format_name: Option<String>,
    pub duration_seconds: Option<f64>,
    pub streams: Vec<RawStream>,
}

/// One stream from an ffprobe document.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RawStream {
    pub codec_type: Option<String>,
    pub codec_name: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub frame_rate: Option<FrameRate>,
    pub duration_seconds: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub attached_pic: bool,
}

pub(crate) fn probe_raw(path: &Path) -> Result<RawProbe> {
    let output = execute(FFPROBE, &probe_args(path))?;
    ensure_success(FFPROBE, &output)?;
    let stdout = String::from_utf8(output.stdout)
        .with_context(|| format!("ffprobe output for {} is not UTF-8", path.display()))?;
    parse_raw_probe(&stdout)
        .with_context(|| format!("could not read media info for {}", path.display()))
}

pub(crate) fn parse_raw_probe(json: &str) -> Result<RawProbe> {
    let document: ProbeDocument =
        serde_json::from_str(json).context("ffprobe did not return the expected JSON")?;
    let streams = document
        .streams
        .iter()
        .map(|stream| RawStream {
            codec_type: stream.codec_type.clone(),
            codec_name: stream.codec_name.clone(),
            width: stream.width,
            height: stream.height,
            frame_rate: usable_rate(&stream.avg_frame_rate)
                .or_else(|| usable_rate(&stream.r_frame_rate)),
            duration_seconds: stream
                .duration
                .as_deref()
                .and_then(|raw| parse_duration(raw).ok()),
            sample_rate: stream
                .sample_rate
                .as_deref()
                .and_then(|raw| raw.parse().ok()),
            channels: stream.channels,
            attached_pic: stream.disposition.attached_pic != 0,
        })
        .collect();
    let format_name = document
        .format
        .as_ref()
        .and_then(|format| format.format_name.clone());
    let duration_seconds = document
        .format
        .as_ref()
        .and_then(|format| format.duration.as_deref())
        .and_then(|raw| parse_duration(raw).ok());
    Ok(RawProbe {
        format_name,
        duration_seconds,
        streams,
    })
}

pub(crate) fn parse_media_duration(json: &str) -> Result<f64> {
    let document: ProbeDocument =
        serde_json::from_str(json).context("ffprobe did not return the expected JSON")?;
    let raw = document
        .format
        .as_ref()
        .and_then(|format| format.duration.as_deref())
        .or_else(|| {
            document
                .streams
                .iter()
                .find_map(|stream| stream.duration.as_deref())
        })
        .context("media file has no duration")?;
    parse_duration(raw)
}

/// One extra audio file mixed onto the joined scenes.
#[derive(Debug, Clone)]
pub(crate) struct MixTrack {
    pub path: PathBuf,
    pub role: TrackRole,
    pub start_ms: u64,
    pub volume: f64,
    /// Used to place a music fade-out. Other roles can pass the video duration.
    pub source_duration_seconds: f64,
    pub fade_in_ms: u64,
    pub fade_out_ms: u64,
}

/// Which configured source a mix input came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackRole {
    Voice,
    Music,
    Effect,
}

/// One burned subtitle image.
#[derive(Debug, Clone)]
pub(crate) struct OverlayCue {
    pub path: PathBuf,
    pub x: i32,
    pub y: i32,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// The joined video plus any mix inputs and subtitle overlays.
pub(crate) struct FinishRequest<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub duration_seconds: f64,
    pub spec: &'a VideoSpec,
    pub mix: &'a [MixTrack],
    pub overlays: &'a [OverlayCue],
}

/// Arguments that mix project audio and burn subtitle overlays.
///
/// Audio files and PNG paths are separate arguments. The filter graph only
/// contains timings and gains, so spaces in those paths stay intact.
/// Video is copied when there are no overlays, so subtitle-free mixes do not
/// re-encode the normalized picture. `-t` stops music, effects, and looped
/// subtitle images from extending the video.
pub(crate) fn finish_args(request: &FinishRequest<'_>) -> Result<Vec<OsString>> {
    if request.mix.is_empty() && request.overlays.is_empty() {
        bail!("nothing to mix or burn");
    }
    if !request.duration_seconds.is_finite() || request.duration_seconds <= 0.0 {
        bail!(
            "video duration {:.3} is not usable",
            request.duration_seconds
        );
    }
    let graph = filter_graph(request.mix, request.overlays, request.duration_seconds)?;
    let duration = format!("{:.6}", request.duration_seconds);
    let mut args = Vec::new();
    push_str(
        &mut args,
        &["-hide_banner", "-loglevel", "error", "-nostdin", "-n", "-i"],
    );
    args.push(request.input.as_os_str().to_os_string());
    for cue in request.overlays {
        push_str(&mut args, &["-loop", "1", "-i"]);
        args.push(cue.path.as_os_str().to_os_string());
    }
    for track in request.mix {
        push_str(&mut args, &["-i"]);
        args.push(track.path.as_os_str().to_os_string());
    }
    push_str(&mut args, &["-filter_complex"]);
    args.push(graph.into());
    if request.overlays.is_empty() {
        push_str(&mut args, &["-map", "0:v:0"]);
    } else {
        push_str(&mut args, &["-map", "[vout]"]);
    }
    if request.mix.is_empty() {
        push_str(&mut args, &["-map", "0:a:0"]);
    } else {
        push_str(&mut args, &["-map", "[aout]"]);
    }
    if request.overlays.is_empty() {
        push_str(&mut args, &["-c:v", "copy"]);
    } else {
        push_str(
            &mut args,
            &[
                "-c:v",
                "libx264",
                "-preset",
                request.spec.preset.as_str(),
                "-b:v",
                request.spec.video_bitrate.as_str(),
                "-pix_fmt",
                "yuv420p",
            ],
        );
    }
    if request.mix.is_empty() {
        push_str(&mut args, &["-c:a", "copy"]);
    } else {
        push_str(
            &mut args,
            &[
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-b:a",
                request.spec.audio_bitrate.as_str(),
            ],
        );
    }
    push_str(
        &mut args,
        &["-t", duration.as_str(), "-movflags", "+faststart"],
    );
    args.push(request.output.as_os_str().to_os_string());
    Ok(args)
}

fn filter_graph(mix: &[MixTrack], overlays: &[OverlayCue], duration: f64) -> Result<String> {
    let mut parts = Vec::new();
    if !overlays.is_empty() {
        parts.push(video_graph(overlays));
    }
    if !mix.is_empty() {
        parts.push(audio_graph(mix, overlays.len(), duration)?);
    }
    Ok(parts.join(";"))
}

fn video_graph(overlays: &[OverlayCue]) -> String {
    let mut current = "0:v".to_string();
    let mut graph = String::new();
    for (index, cue) in overlays.iter().enumerate() {
        if index > 0 {
            graph.push(';');
        }
        let next = if index + 1 == overlays.len() {
            "vout".to_string()
        } else {
            format!("v{index}")
        };
        let input = index + 1;
        graph.push_str(&format!(
            "[{current}][{input}:v]overlay=x={x}:y={y}:enable='between(t,{start:.3},{end:.3})'[{next}]",
            x = cue.x.max(0),
            y = cue.y.max(0),
            start = cue.start_seconds,
            end = cue.end_seconds,
        ));
        current = next;
    }
    graph
}

fn audio_graph(mix: &[MixTrack], overlay_count: usize, duration: f64) -> Result<String> {
    let mut chains = Vec::new();
    chains.push(audio_chain(&ChainSpec {
        input: "0:a",
        label: "base",
        start_ms: 0,
        volume: 1.0,
        fade_in: 0.0,
        fade_out: 0.0,
        fade_out_at: 0.0,
        duration,
    }));
    let mut voice = false;
    let mut music = false;
    let mut effects = Vec::new();
    for (index, track) in mix.iter().enumerate() {
        let input = format!("{}:a", 1 + overlay_count + index);
        let label = match track.role {
            TrackRole::Voice => "voice".to_string(),
            TrackRole::Music => "music".to_string(),
            TrackRole::Effect => format!("fx{index}"),
        };
        let (fade_in, fade_out, fade_out_at) = fade_window(track, duration);
        chains.push(audio_chain(&ChainSpec {
            input: &input,
            label: &label,
            start_ms: track.start_ms,
            volume: track.volume,
            fade_in,
            fade_out,
            fade_out_at,
            duration,
        }));
        match track.role {
            TrackRole::Voice => voice = true,
            TrackRole::Music => music = true,
            TrackRole::Effect => effects.push(label),
        }
    }
    let voice_label = if voice && music {
        chains.push("[voice]asplit=2[voice_mix][voice_key]".to_string());
        chains.push(
            "[music][voice_key]sidechaincompress=threshold=0.05:ratio=8:attack=20:release=250:level_sc=1[music_mix]"
                .to_string(),
        );
        "voice_mix"
    } else if voice {
        "voice"
    } else {
        ""
    };
    let music_label = if voice && music {
        "music_mix"
    } else if music {
        "music"
    } else {
        ""
    };
    let mut labels = vec!["base".to_string()];
    if voice {
        labels.push(voice_label.to_string());
    }
    if music {
        labels.push(music_label.to_string());
    }
    labels.extend(effects);
    let pads: String = labels.iter().map(|label| format!("[{label}]")).collect();
    chains.push(format!(
        "{pads}amix=inputs={}:duration=first:dropout_transition=0:normalize=0,alimiter=limit=0.95:level=disabled,aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[aout]",
        labels.len()
    ));
    Ok(chains.join(";"))
}

struct ChainSpec<'a> {
    input: &'a str,
    label: &'a str,
    start_ms: u64,
    volume: f64,
    fade_in: f64,
    fade_out: f64,
    fade_out_at: f64,
    duration: f64,
}

fn audio_chain(spec: &ChainSpec<'_>) -> String {
    let mut chain = format!(
        "[{}]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo",
        spec.input
    );
    chain.push_str(&format!(",volume={:.4}", spec.volume));
    // Fades are applied before a delay is inserted. A track that starts later
    // fades across its own samples; a track that starts at zero fades on the
    // output timeline.
    let origin = spec.start_ms as f64 / 1000.0;
    if spec.fade_in >= 0.001 {
        let start = if spec.start_ms > 0 { 0.0 } else { origin };
        chain.push_str(&format!(",afade=t=in:st={start:.3}:d={:.3}", spec.fade_in));
    }
    if spec.fade_out >= 0.001 {
        let at = if spec.start_ms > 0 {
            (spec.fade_out_at - origin).max(0.0)
        } else {
            spec.fade_out_at
        };
        chain.push_str(&format!(",afade=t=out:st={at:.3}:d={:.3}", spec.fade_out));
    }
    chain.push_str(&format!(
        ",atrim=end={duration:.6},apad=whole_dur={duration:.6}",
        duration = spec.duration,
    ));
    if spec.start_ms > 0 {
        // atrim after adelay discards the shifted samples when the graph
        // timebase comes from AAC encoder priming. Trim first, then insert
        // silence so the delay is actual audio.
        chain.push_str(&format!(",adelay={}:all=1", spec.start_ms));
    } else {
        chain.push_str(",asetpts=PTS-STARTPTS");
    }
    chain.push_str(&format!("[{}]", spec.label));
    chain
}

/// Fade-in starts when the track starts. Fade-out ends at the earlier of the
/// source's end and the video's end, so a short or a long bed both fade
/// inside the picture.
fn fade_window(track: &MixTrack, video_duration: f64) -> (f64, f64, f64) {
    let start = track.start_ms as f64 / 1000.0;
    let end = (start + track.source_duration_seconds.max(0.0))
        .min(video_duration)
        .max(start);
    let span = end - start;
    let fade_in = (track.fade_in_ms as f64 / 1000.0).min(span);
    let fade_out = (track.fade_out_ms as f64 / 1000.0).min((span - fade_in).max(0.0));
    let fade_in = if fade_in < 0.001 { 0.0 } else { fade_in };
    let fade_out = if fade_out < 0.001 { 0.0 } else { fade_out };
    (fade_in, fade_out, end - fade_out)
}

fn execute(program: &str, args: &[OsString]) -> Result<Output> {
    eprintln!("+ {}", format_command(program, args));
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|err| {
            if err.kind() == ErrorKind::NotFound {
                anyhow!("{program} was not found on PATH")
            } else {
                anyhow!("failed to start {program}: {err}")
            }
        })
}

fn ensure_success(program: &str, output: &Output) -> Result<()> {
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        bail!("{program} failed with status {}", output.status);
    }
    bail!("{program} failed with status {}: {stderr}", output.status)
}

fn push_str(args: &mut Vec<OsString>, values: &[&str]) {
    for value in values {
        args.push((*value).into());
    }
}

fn usable_rate(raw: &Option<String>) -> Option<FrameRate> {
    parse_frame_rate(raw.as_deref()?).ok()
}

fn parse_frame_rate(raw: &str) -> Result<FrameRate> {
    let raw = raw.trim();
    let (numerator, denominator) = if let Some((numerator, denominator)) = raw.split_once('/') {
        (parse_u32(numerator)?, parse_u32(denominator)?)
    } else {
        (parse_u32(raw)?, 1)
    };
    if numerator == 0 || denominator == 0 {
        bail!("frame rate {raw} is not usable");
    }
    Ok(FrameRate {
        numerator,
        denominator,
    })
}

fn parse_u32(raw: &str) -> Result<u32> {
    raw.trim()
        .parse()
        .with_context(|| format!("invalid frame rate value {raw}"))
}

fn parse_duration(raw: &str) -> Result<f64> {
    let value: f64 = raw
        .trim()
        .parse()
        .with_context(|| format!("invalid duration {raw}"))?;
    if !value.is_finite() || value <= 0.0 {
        bail!("duration {raw} is not usable");
    }
    Ok(value)
}

#[derive(Debug, Deserialize)]
struct ProbeDocument {
    streams: Vec<ProbeStream>,
    #[serde(default)]
    format: Option<ProbeFormat>,
}

#[derive(Debug, Deserialize)]
struct ProbeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    avg_frame_rate: Option<String>,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    sample_rate: Option<String>,
    #[serde(default)]
    channels: Option<u32>,
    #[serde(default)]
    disposition: Disposition,
}

#[derive(Debug, Default, Deserialize)]
struct Disposition {
    #[serde(default)]
    attached_pic: u8,
}

#[derive(Debug, Deserialize)]
struct ProbeFormat {
    duration: Option<String>,
    #[serde(default)]
    format_name: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    fn sample_spec() -> VideoSpec {
        VideoSpec {
            width: 1080,
            height: 1920,
            fps: 30,
            video_bitrate: "4M".to_string(),
            audio_bitrate: "128k".to_string(),
            preset: "veryfast".to_string(),
        }
    }

    #[test]
    fn probe_args_request_json() {
        assert_eq!(
            strings(&probe_args(Path::new("scenes/hook.mp4"))),
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-print_format",
                "json",
                "-show_streams",
                "-show_format",
                "scenes/hook.mp4",
            ]
        );
    }

    #[test]
    fn normalize_args_for_a_silent_scene_add_silence_and_do_not_overwrite() {
        let args = strings(&normalize_args(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            &sample_spec(),
            false,
            1.5,
        ));
        assert_eq!(
            args,
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-n",
                "-i",
                "in.mp4",
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=48000:cl=stereo:d=1.500000",
                "-vf",
                "scale=1080:1920:force_original_aspect_ratio=decrease,pad=1080:1920:(ow-iw)/2:(oh-ih)/2:color=black,fps=30,setsar=1,tpad=stop_mode=clone:stop=-1",
                "-map",
                "0:v:0",
                "-map",
                "1:a:0",
                "-t",
                "1.500000",
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-b:v",
                "4M",
                "-pix_fmt",
                "yuv420p",
                "-r",
                "30",
                "-c:a",
                "aac",
                "-ar",
                "48000",
                "-ac",
                "2",
                "-b:a",
                "128k",
                "-movflags",
                "+faststart",
                "out.mp4",
            ]
        );
        assert!(!args.iter().any(|arg| arg == "-y"));
        assert!(!args.iter().any(|arg| arg == "-shortest"));
    }

    #[test]
    fn normalize_args_keep_source_audio() {
        let args = strings(&normalize_args(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            &sample_spec(),
            true,
            0.5,
        ));
        assert!(args.iter().any(|arg| arg == "0:a:0"));
        assert!(!args.iter().any(|arg| arg.contains("anullsrc")));
        assert!(args.iter().any(|arg| arg == "0.500000"));
        assert!(!args.iter().any(|arg| arg == "-shortest"));
        assert_eq!(args.last().map(String::as_str), Some("out.mp4"));
    }

    #[test]
    fn concat_args_copy_the_segments() {
        assert_eq!(
            strings(&concat_args(
                Path::new("concat.txt"),
                Path::new("combined.mp4")
            )),
            vec![
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-n",
                "-f",
                "concat",
                "-safe",
                "0",
                "-i",
                "concat.txt",
                "-c",
                "copy",
                "-movflags",
                "+faststart",
                "combined.mp4",
            ]
        );
    }

    #[test]
    fn concat_list_keeps_order_and_escapes_paths() {
        let list = concat_list(&[
            PathBuf::from("/tmp/scene-000.mp4"),
            PathBuf::from("/tmp/scene-001.mp4"),
        ]);
        assert_eq!(
            list,
            "file '/tmp/scene-000.mp4'\nfile '/tmp/scene-001.mp4'\n"
        );

        let quoted = concat_list(&[PathBuf::from("/tmp/my clip's.mp4")]);
        assert_eq!(quoted, "file '/tmp/my clip'\\''s.mp4'\n");

        let windows = concat_list(&[PathBuf::from(r"C:\clips\a.mp4")]);
        assert_eq!(windows, "file 'C:\\clips\\a.mp4'\n");
    }

    #[test]
    fn aligns_duration_to_output_frames() {
        assert_eq!(aligned_duration(0.5, 30), "0.500000");
        assert_eq!(aligned_duration(1.0, 30), "1.000000");
        assert_eq!(aligned_duration(2.0, 30), "2.000000");
        assert_eq!(aligned_duration(0.01, 30), "0.033333");
    }

    #[test]
    fn command_log_quotes_paths_with_spaces() {
        let args = vec![OsString::from("scenes/hook clip.mp4")];
        assert_eq!(
            format_command("ffprobe", &args),
            "ffprobe \"scenes/hook clip.mp4\""
        );
    }

    #[test]
    fn parses_ffprobe_json() {
        let info = parse_probe_json(
            r#"{
                "streams": [
                    {
                        "codec_type": "video",
                        "codec_name": "h264",
                        "width": 1920,
                        "height": 1080,
                        "avg_frame_rate": "30/1",
                        "duration": "9.0",
                        "profile": "High"
                    },
                    { "codec_type": "audio", "codec_name": "aac" }
                ],
                "format": { "duration": "2.5" }
            }"#,
        )
        .unwrap();

        assert_eq!(info.width, 1920);
        assert_eq!(info.height, 1080);
        assert_eq!(info.video_codec, "h264");
        assert_eq!(
            info.frame_rate,
            FrameRate {
                numerator: 30,
                denominator: 1
            }
        );
        assert!((info.duration_seconds - 2.5).abs() < 0.001);
        assert!((info.video_duration_seconds - 9.0).abs() < 0.001);
        assert!(info.has_audio);
        assert_eq!(info.audio_codec.as_deref(), Some("aac"));
        assert!(info.audio_duration_seconds.is_none());
    }

    #[test]
    fn ignores_attached_pictures_and_unusable_average_frame_rate() {
        let info = parse_probe_json(
            r#"{
                "streams": [
                    {
                        "codec_type": "video",
                        "codec_name": "mjpeg",
                        "width": 10,
                        "height": 10,
                        "avg_frame_rate": "90000/1",
                        "disposition": { "attached_pic": 1 }
                    },
                    {
                        "codec_type": "video",
                        "codec_name": "h264",
                        "width": 100,
                        "height": 200,
                        "avg_frame_rate": "0/0",
                        "r_frame_rate": "24000/1001"
                    }
                ],
                "format": { "duration": "1.0" }
            }"#,
        )
        .unwrap();

        assert_eq!(info.width, 100);
        assert_eq!(info.height, 200);
        assert_eq!(info.video_codec, "h264");
        assert_eq!(
            info.frame_rate,
            FrameRate {
                numerator: 24000,
                denominator: 1001
            }
        );
        assert!(!info.has_audio);
    }

    #[test]
    fn rejects_media_without_video() {
        let err =
            parse_probe_json(r#"{ "streams": [{ "codec_type": "audio", "codec_name": "aac" }] }"#)
                .unwrap_err();
        assert!(err.to_string().contains("no video stream"), "{err}");
    }

    #[test]
    fn reads_duration_from_audio_without_video() {
        let duration = parse_media_duration(
            r#"{ "streams": [{ "codec_type": "audio", "codec_name": "aac", "duration": "1.25" }] }"#,
        )
        .unwrap();
        assert!((duration - 1.25).abs() < 0.001);
    }

    #[test]
    fn finish_args_mix_voice_music_and_effects_without_extending_video() {
        let spec = sample_spec();
        let mix = vec![
            MixTrack {
                path: PathBuf::from("my voice.wav"),
                role: TrackRole::Voice,
                start_ms: 200,
                volume: 1.0,
                source_duration_seconds: 1.5,
                fade_in_ms: 0,
                fade_out_ms: 0,
            },
            MixTrack {
                path: PathBuf::from("bed.mp3"),
                role: TrackRole::Music,
                start_ms: 0,
                volume: 0.25,
                source_duration_seconds: 5.0,
                fade_in_ms: 300,
                fade_out_ms: 400,
            },
            MixTrack {
                path: PathBuf::from("hit.wav"),
                role: TrackRole::Effect,
                start_ms: 800,
                volume: 0.8,
                source_duration_seconds: 1.5,
                fade_in_ms: 0,
                fade_out_ms: 0,
            },
        ];
        let args = strings(
            &finish_args(&FinishRequest {
                input: Path::new("combined.mp4"),
                output: Path::new("finished.mp4"),
                duration_seconds: 1.5,
                spec: &spec,
                mix: &mix,
                overlays: &[],
            })
            .unwrap(),
        );
        let graph = args
            .iter()
            .find(|arg| arg.contains("amix="))
            .expect("filter graph");
        assert!(
            graph.contains("aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo")
        );
        assert!(graph.contains("adelay=200:all=1"));
        assert!(graph.contains("volume=1.0000"));
        assert!(graph.contains("volume=0.2500"));
        assert!(graph.contains("adelay=800:all=1"));
        assert!(graph.contains("afade=t=in:st=0.000:d=0.300"));
        assert!(graph.contains("afade=t=out"));
        assert!(graph.contains("sidechaincompress="));
        assert!(graph.contains("amix=inputs=4:duration=first:dropout_transition=0:normalize=0"));
        assert!(graph.contains("alimiter=limit=0.95:level=disabled"));
        assert!(graph.contains("atrim=end=1.500000"));
        assert!(args.iter().any(|arg| arg == "my voice.wav"));
        assert!(args.iter().any(|arg| arg == "-c:v"));
        assert!(has_flag(&args, "-c:v", "copy"));
        assert!(has_flag(&args, "-t", "1.500000"));
        assert_eq!(args.last().map(String::as_str), Some("finished.mp4"));
        assert!(
            !args
                .iter()
                .any(|arg| arg == "-y" || arg == "sh" || arg == "-c")
        );
    }

    #[test]
    fn finish_args_skip_fades_and_ducking_for_voice_only() {
        let spec = sample_spec();
        let mix = vec![MixTrack {
            path: PathBuf::from("voice.wav"),
            role: TrackRole::Voice,
            start_ms: 0,
            volume: 1.0,
            source_duration_seconds: 1.0,
            fade_in_ms: 0,
            fade_out_ms: 0,
        }];
        let graph = strings(
            &finish_args(&FinishRequest {
                input: Path::new("combined.mp4"),
                output: Path::new("finished.mp4"),
                duration_seconds: 1.0,
                spec: &spec,
                mix: &mix,
                overlays: &[],
            })
            .unwrap(),
        )
        .into_iter()
        .find(|arg| arg.contains("amix="))
        .unwrap();
        assert!(!graph.contains("afade="));
        assert!(!graph.contains("sidechaincompress"));
        assert!(graph.contains("amix=inputs=2:"));
    }

    #[test]
    fn finish_args_burn_subtitles_and_keep_audio_copy() {
        let spec = sample_spec();
        let overlays = vec![OverlayCue {
            path: PathBuf::from("cue's #1.png"),
            x: 100,
            y: 1600,
            start_seconds: 0.2,
            end_seconds: 1.0,
        }];
        let args = strings(
            &finish_args(&FinishRequest {
                input: Path::new("combined.mp4"),
                output: Path::new("finished.mp4"),
                duration_seconds: 1.5,
                spec: &spec,
                mix: &[],
                overlays: &overlays,
            })
            .unwrap(),
        );
        assert!(args.iter().any(|arg| arg == "cue's #1.png"));
        let graph = args.iter().find(|arg| arg.contains("overlay=")).unwrap();
        assert!(graph.contains("overlay=x=100:y=1600:enable='between(t,0.200,1.000)'[vout]"));
        assert!(!graph.contains("cue"));
        assert!(has_flag(&args, "-c:v", "libx264"));
        assert!(has_flag(&args, "-c:a", "copy"));
        assert!(has_flag(&args, "-loop", "1"));
    }

    fn has_flag(args: &[String], flag: &str, value: &str) -> bool {
        args.windows(2)
            .any(|pair| pair[0] == flag && pair[1] == value)
    }
}
