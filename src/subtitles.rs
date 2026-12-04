//! Read SRT cues and draw them into PNG overlays.
//!
//! The `subtitles` and `drawtext` FFmpeg filters need libass or libfreetype.
//! The Homebrew FFmpeg 9 build used here has neither, so cues are rasterized
//! with `fontdue` and composited by FFmpeg's `overlay` filter. Paths stay in
//! separate process arguments and never go inside the filter graph.

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use fontdue::{Font, FontSettings, Metrics};

/// One timed caption after parsing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SubtitleCue {
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub text: String,
}

/// A PNG ready to overlay on the 1080x1920 frame.
#[derive(Debug, Clone)]
pub(crate) struct PlacedCue {
    pub path: PathBuf,
    pub x: i32,
    pub y: i32,
    pub start_seconds: f64,
    pub end_seconds: f64,
}

/// Style used while drawing. Colors are straight RGBA.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DrawStyle {
    pub font_size: f32,
    pub color: [u8; 4],
    pub outline: u32,
    pub margin_bottom: u32,
}

/// Parse an SRT document. Empty cues are skipped. The text is UTF-8.
pub(crate) fn parse_srt(text: &str) -> Result<Vec<SubtitleCue>> {
    let text = text
        .trim_start_matches('\u{feff}')
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let cue_number = cues.len() + 1;
        let (time_line, text_lines) = if lines[0].contains("-->") {
            (lines[0], &lines[1..])
        } else if lines.len() > 1 && lines[1].contains("-->") {
            (lines[1], &lines[2..])
        } else {
            bail!("subtitle cue {cue_number} is missing a timestamp");
        };
        let (start, end) = parse_range(time_line)
            .map_err(|err| anyhow!("subtitle cue {cue_number} has an invalid timestamp: {err}"))?;
        if end <= start {
            bail!("subtitle cue {cue_number} ends before it starts");
        }
        let body = text_lines.join("\n");
        if body.trim().is_empty() {
            continue;
        }
        cues.push(SubtitleCue {
            start_seconds: start,
            end_seconds: end,
            text: body,
        });
    }
    Ok(cues)
}

/// `white` or `#RGB` / `#RRGGBB` / `#RRGGBBAA`.
pub(crate) fn parse_font_color(raw: &str) -> Result<[u8; 4]> {
    let value = raw.trim();
    if let Some(hex) = value.strip_prefix('#') {
        return parse_hex_color(hex).map_err(|_| {
            anyhow!("subtitle font color '{raw}' is not a known name or #RGB/#RRGGBB/#RRGGBBAA hex")
        });
    }
    let named = match value.to_ascii_lowercase().as_str() {
        "white" => [255, 255, 255, 255],
        "black" => [0, 0, 0, 255],
        "yellow" => [255, 255, 0, 255],
        "red" => [255, 0, 0, 255],
        "green" => [0, 255, 0, 255],
        "blue" => [0, 0, 255, 255],
        "cyan" => [0, 255, 255, 255],
        "magenta" => [255, 0, 255, 255],
        "orange" => [255, 165, 0, 255],
        _ => bail!("subtitle font color '{raw}' is not a known name or #RGB/#RRGGBB/#RRGGBBAA hex"),
    };
    Ok(named)
}

/// Use the configured font, or the first system font that exists.
pub(crate) fn resolve_font(configured: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = configured {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        bail!("subtitle font not found: {}", path.display());
    }
    font_candidates()
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| {
            anyhow!(
                "no font available for subtitles; set subtitles.font_file to a .ttf or .otf file"
            )
        })
}

fn font_candidates() -> Vec<PathBuf> {
    [
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/Library/Fonts/Arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        r"C:\Windows\Fonts\arialuni.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect()
}

/// Draw every cue into `directory` and return overlay positions.
pub(crate) fn render_cues(
    font_path: &Path,
    cues: &[SubtitleCue],
    style: DrawStyle,
    frame_width: u32,
    frame_height: u32,
    directory: &Path,
) -> Result<Vec<PlacedCue>> {
    let bytes = fs::read(font_path)
        .with_context(|| format!("failed to read font {}", font_path.display()))?;
    let font = Font::from_bytes(bytes, FontSettings::default())
        .map_err(|err| anyhow!("could not read font {}: {err}", font_path.display()))?;
    let mut placed = Vec::new();
    for (index, cue) in cues.iter().enumerate() {
        let Some(image) = rasterize_cue(&font, &cue.text, style, frame_width)? else {
            continue;
        };
        let path = directory.join(format!("cue-{index:03}.png"));
        write_png(&path, image.width, image.height, &image.pixels)?;
        let x = ((frame_width as i32 - image.width as i32) / 2).max(0);
        let y = (frame_height as i32 - style.margin_bottom as i32 - image.height as i32).max(0);
        placed.push(PlacedCue {
            path,
            x,
            y,
            start_seconds: cue.start_seconds,
            end_seconds: cue.end_seconds,
        });
    }
    Ok(placed)
}

struct RgbaImage {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

fn rasterize_cue(
    font: &Font,
    text: &str,
    style: DrawStyle,
    frame_width: u32,
) -> Result<Option<RgbaImage>> {
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.iter().all(|line| line.trim().is_empty()) {
        return Ok(None);
    }
    let outline = style.outline.min(8);
    let available = (frame_width as i32 - 64 - outline as i32 * 2).max(1);
    let mut size = style.font_size.max(1.0);
    let widest = lines
        .iter()
        .map(|line| text_width(font, line, size))
        .max()
        .unwrap_or(0);
    if widest > available {
        size = (size * available as f32 / widest as f32).max(8.0);
    }

    let line_metrics = font
        .horizontal_line_metrics(size)
        .context("font has no line metrics at the subtitle size")?;
    let line_height = line_metrics.new_line_size.ceil().max(1.0) as i32;
    let content_width = lines
        .iter()
        .map(|line| text_width(font, line, size))
        .max()
        .unwrap_or(0)
        .max(1);
    let width = content_width + outline as i32 * 2;
    let height = line_height * lines.len() as i32 + outline as i32 * 2;
    if width > 4096 || height > 4096 {
        bail!("subtitle cue is too large to render");
    }
    let width = width as u32;
    let height = height as u32;
    let mut pixels = vec![0u8; width as usize * height as usize * 4];
    let ascent = line_metrics.ascent.ceil() as i32;
    for (line_index, line) in lines.iter().enumerate() {
        let line_width = text_width(font, line, size);
        let mut pen_x = outline as i32 + (content_width - line_width) / 2;
        let baseline = outline as i32 + ascent + line_index as i32 * line_height;
        for ch in line.chars() {
            paint_glyph(
                &mut Canvas {
                    pixels: &mut pixels,
                    width,
                    height,
                },
                &GlyphPaint {
                    font,
                    ch,
                    size,
                    pen_x,
                    baseline,
                    color: style.color,
                    outline,
                },
            );
            pen_x += font.metrics(ch, size).advance_width.round() as i32;
        }
    }
    if pixels.chunks(4).all(|pixel| pixel[3] == 0) {
        return Ok(None);
    }
    Ok(Some(RgbaImage {
        width,
        height,
        pixels,
    }))
}

struct Canvas<'a> {
    pixels: &'a mut [u8],
    width: u32,
    height: u32,
}

struct GlyphPaint<'a> {
    font: &'a Font,
    ch: char,
    size: f32,
    pen_x: i32,
    baseline: i32,
    color: [u8; 4],
    outline: u32,
}

fn paint_glyph(canvas: &mut Canvas<'_>, glyph: &GlyphPaint<'_>) {
    let (metrics, bitmap) = glyph.font.rasterize(glyph.ch, glyph.size);
    if metrics.width == 0 || metrics.height == 0 {
        return;
    }
    if glyph.outline > 0 {
        let radius = glyph.outline as i32;
        let radius_sq = radius * radius;
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                if dx * dx + dy * dy <= radius_sq {
                    blit(
                        canvas,
                        &bitmap,
                        &metrics,
                        glyph.pen_x + dx,
                        glyph.baseline + dy,
                        [0, 0, 0, 255],
                    );
                }
            }
        }
    }
    blit(
        canvas,
        &bitmap,
        &metrics,
        glyph.pen_x,
        glyph.baseline,
        glyph.color,
    );
}

fn blit(
    canvas: &mut Canvas<'_>,
    bitmap: &[u8],
    metrics: &Metrics,
    pen_x: i32,
    baseline: i32,
    color: [u8; 4],
) {
    let dest_x = pen_x + metrics.xmin;
    let dest_y = baseline - metrics.ymin - metrics.height as i32;
    for row in 0..metrics.height {
        for col in 0..metrics.width {
            let coverage = bitmap[row * metrics.width + col];
            if coverage == 0 {
                continue;
            }
            let x = dest_x + col as i32;
            let y = dest_y + row as i32;
            if x < 0 || y < 0 || x >= canvas.width as i32 || y >= canvas.height as i32 {
                continue;
            }
            let index = (y as usize * canvas.width as usize + x as usize) * 4;
            blend(&mut canvas.pixels[index..index + 4], color, coverage);
        }
    }
}

fn blend(dst: &mut [u8], color: [u8; 4], coverage: u8) {
    let src_a = coverage as f32 / 255.0 * color[3] as f32 / 255.0;
    if src_a <= 0.0 {
        return;
    }
    for channel in 0..3 {
        let source = color[channel] as f32;
        let current = dst[channel] as f32;
        dst[channel] = (source * src_a + current * (1.0 - src_a)).round() as u8;
    }
    let dst_a = dst[3] as f32 / 255.0;
    dst[3] = ((src_a + dst_a * (1.0 - src_a)) * 255.0).round() as u8;
}

fn text_width(font: &Font, text: &str, px: f32) -> i32 {
    text.chars()
        .map(|ch| font.metrics(ch, px).advance_width)
        .sum::<f32>()
        .ceil() as i32
}

fn write_png(path: &Path, width: u32, height: u32, pixels: &[u8]) -> Result<()> {
    let file = File::create(path)
        .with_context(|| format!("failed to create subtitle image {}", path.display()))?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .write_header()
        .context("failed to write subtitle image header")?
        .write_image_data(pixels)
        .context("failed to write subtitle image")?;
    Ok(())
}

fn parse_range(line: &str) -> Result<(f64, f64)> {
    let (start, end) = line
        .split_once("-->")
        .context("expected '-->' between two timestamps")?;
    let end = end
        .split_whitespace()
        .next()
        .context("missing end timestamp")?;
    let start = parse_timestamp(start)?;
    let end = parse_timestamp(end)?;
    Ok((start, end))
}

fn parse_timestamp(raw: &str) -> Result<f64> {
    let raw = raw.trim();
    let (clock, fraction) = raw
        .split_once([',', '.'])
        .context("timestamp needs milliseconds, such as 00:00:01,000")?;
    if fraction.len() != 3 || !fraction.chars().all(|ch| ch.is_ascii_digit()) {
        bail!("milliseconds must be three digits");
    }
    let mut parts = clock.split(':');
    let hours = parse_clock_part(parts.next().context("missing hours")?)?;
    let minutes = parse_clock_part(parts.next().context("missing minutes")?)?;
    let seconds = parse_clock_part(parts.next().context("missing seconds")?)?;
    if parts.next().is_some() {
        bail!("too many time fields");
    }
    if minutes > 59 || seconds > 59 {
        bail!("minutes and seconds must be below 60");
    }
    let millis: f64 = fraction.parse().context("invalid milliseconds")?;
    Ok(
        f64::from(hours) * 3600.0
            + f64::from(minutes) * 60.0
            + f64::from(seconds)
            + millis / 1000.0,
    )
}

fn parse_clock_part(raw: &str) -> Result<u32> {
    if raw.is_empty() || !raw.chars().all(|ch| ch.is_ascii_digit()) {
        bail!("invalid time value {raw}");
    }
    raw.parse().context("invalid time value")
}

fn parse_hex_color(hex: &str) -> Result<[u8; 4]> {
    let expanded;
    let hex = match hex.len() {
        3 | 4 => {
            expanded = hex.chars().flat_map(|ch| [ch, ch]).collect::<String>();
            expanded.as_str()
        }
        6 | 8 => hex,
        _ => bail!("bad hex length"),
    };
    if !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
        bail!("bad hex digit");
    }
    let byte = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).unwrap_or(0);
    let alpha = if hex.len() == 8 { byte(6) } else { 255 };
    Ok([byte(0), byte(2), byte(4), alpha])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_cues_including_utf8() {
        let cues = parse_srt(
            "\u{feff}1\r\n00:00:00,500 --> 00:00:02,000\r\nHello café\r\n\r\n2\n00:00:02.000 --> 00:00:03.250\nこんにちは\nsecond line\n",
        )
        .unwrap();
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_seconds - 0.5).abs() < 0.0001);
        assert!((cues[0].end_seconds - 2.0).abs() < 0.0001);
        assert_eq!(cues[0].text, "Hello café");
        assert_eq!(cues[1].text, "こんにちは\nsecond line");
        assert!((cues[1].end_seconds - 3.25).abs() < 0.0001);
    }

    #[test]
    fn rejects_a_cue_that_ends_too_soon() {
        let err = parse_srt("1\n00:00:02,000 --> 00:00:01,000\nNope\n").unwrap_err();
        assert!(err.to_string().contains("ends before it starts"), "{err}");
    }

    #[test]
    fn parses_named_and_hex_colors() {
        assert_eq!(parse_font_color("White").unwrap(), [255, 255, 255, 255]);
        assert_eq!(parse_font_color("#0f8").unwrap(), [0, 255, 136, 255]);
        assert_eq!(parse_font_color("#112233").unwrap(), [17, 34, 51, 255]);
        assert_eq!(parse_font_color("#11223380").unwrap(), [17, 34, 51, 128]);
        assert!(parse_font_color("nope").is_err());
        assert!(parse_font_color("#gg0000").is_err());
    }

    #[test]
    fn draws_opaque_pixels_for_ascii_and_utf8() {
        let font_path = match resolve_font(None) {
            Ok(path) => path,
            Err(_) => return,
        };
        let dir = std::env::temp_dir().join(format!(
            "shorts-engine-subs-{}-{}",
            std::process::id(),
            unique_id()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cues = vec![SubtitleCue {
            start_seconds: 0.0,
            end_seconds: 1.0,
            text: "Hi café".to_string(),
        }];
        let placed = render_cues(
            &font_path,
            &cues,
            DrawStyle {
                font_size: 48.0,
                color: [255, 255, 255, 255],
                outline: 2,
                margin_bottom: 160,
            },
            1080,
            1920,
            &dir,
        )
        .unwrap();
        assert_eq!(placed.len(), 1);
        assert!(placed[0].path.is_file());
        assert!(placed[0].y > 1400, "text should sit near the bottom");
        let _ = fs::remove_dir_all(dir);
    }

    fn unique_id() -> u64 {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        NEXT.fetch_add(1, Ordering::Relaxed)
    }
}
