//! Read image width and height without decoding or rewriting pixels.
//!
//! PNG, JPEG, and WebP headers are enough for a thumbnail check. The file is
//! opened read-only.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ImageSize {
    pub width: u32,
    pub height: u32,
}

/// YouTube's published thumbnail guidance: 1280x720, 16:9, at least 640 wide,
/// and at most 2 MB. A mismatch is a warning. The image is not changed.
pub(crate) fn youtube_thumbnail_warning(size: ImageSize, file_size: u64) -> Option<String> {
    let mut reasons = Vec::new();
    if size.width < 640 || size.height < 360 {
        reasons.push(format!(
            "unsuitable because {width}x{height} is below the 640x360 minimum",
            width = size.width,
            height = size.height,
        ));
    } else if size.width < 1280 || size.height < 720 {
        reasons.push(format!(
            "{width}x{height} is below the 1280x720 recommendation",
            width = size.width,
            height = size.height,
        ));
    }
    let ratio = size.width as f64 / size.height as f64;
    let target = 16.0 / 9.0;
    if (ratio - target).abs() / target > 0.02 {
        reasons.push(format!(
            "unsuitable because the aspect ratio {ratio:.3} is not 16:9"
        ));
    }
    if file_size > 2_000_000 {
        reasons.push(format!(
            "unsuitable because the file is {file_size} bytes and YouTube thumbnails must be 2 MB or smaller"
        ));
    }
    if reasons.is_empty() {
        None
    } else {
        Some(format!(
            "{width}x{height}: {reasons}",
            width = size.width,
            height = size.height,
            reasons = reasons.join("; "),
        ))
    }
}

pub(crate) fn read_image_size(path: &Path) -> Result<ImageSize> {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let bytes = read_prefix(path, 20 * 1024 * 1024)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let (width, height) = match extension.as_str() {
        "png" => png_size(&bytes)?,
        "jpg" | "jpeg" => jpeg_size(&bytes)?,
        "webp" => webp_size(&bytes)?,
        _ => bail!(
            "thumbnail format '{extension}' is not png, jpg, or webp: {}",
            path.display()
        ),
    };
    Ok(ImageSize { width, height })
}

fn read_prefix(path: &Path, max: usize) -> Result<Vec<u8>> {
    let mut file =
        File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    let mut buf = vec![0_u8; max];
    let read = file
        .read(&mut buf)
        .with_context(|| format!("failed to read {}", path.display()))?;
    buf.truncate(read);
    Ok(buf)
}

fn png_size(data: &[u8]) -> Result<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || &data[..8] != SIGNATURE || &data[12..16] != b"IHDR" {
        bail!("png header is missing or truncated");
    }
    let width = u32::from_be_bytes(data[16..20].try_into().expect("4 bytes"));
    let height = u32::from_be_bytes(data[20..24].try_into().expect("4 bytes"));
    if width == 0 || height == 0 {
        bail!("png dimensions are empty");
    }
    Ok((width, height))
}

fn jpeg_size(data: &[u8]) -> Result<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        bail!("jpeg header is missing");
    }
    let mut index = 2;
    while index + 1 < data.len() {
        if data[index] != 0xFF {
            bail!("jpeg marker is missing");
        }
        index += 1;
        while index < data.len() && data[index] == 0xFF {
            index += 1;
        }
        if index >= data.len() {
            break;
        }
        let marker = data[index];
        index += 1;
        // Standalone markers have no length field.
        if marker == 0x01 || marker == 0xD8 || marker == 0xD9 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if index + 1 >= data.len() {
            bail!("jpeg segment is truncated");
        }
        let length = u16::from_be_bytes([data[index], data[index + 1]]) as usize;
        if length < 2 || index + length > data.len() {
            bail!("jpeg segment is truncated");
        }
        if is_sof(marker) {
            if length < 7 {
                bail!("jpeg frame header is truncated");
            }
            let height = u16::from_be_bytes([data[index + 3], data[index + 4]]) as u32;
            let width = u16::from_be_bytes([data[index + 5], data[index + 6]]) as u32;
            if width == 0 || height == 0 {
                bail!("jpeg dimensions are empty");
            }
            return Ok((width, height));
        }
        if marker == 0xDA {
            break;
        }
        index += length;
    }
    bail!("jpeg frame size was not found")
}

fn is_sof(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}

fn webp_size(data: &[u8]) -> Result<(u32, u32)> {
    if data.len() < 16 || &data[0..4] != b"RIFF" || &data[8..12] != b"WEBP" {
        bail!("webp header is missing");
    }
    let mut index = 12;
    while index + 8 <= data.len() {
        let tag = &data[index..index + 4];
        let size =
            u32::from_le_bytes(data[index + 4..index + 8].try_into().expect("4 bytes")) as usize;
        let payload = index + 8;
        if tag == b"VP8X" && size >= 10 && payload + 10 <= data.len() {
            let width = 1
                + u32::from(data[payload + 4])
                + (u32::from(data[payload + 5]) << 8)
                + (u32::from(data[payload + 6]) << 16);
            let height = 1
                + u32::from(data[payload + 7])
                + (u32::from(data[payload + 8]) << 8)
                + (u32::from(data[payload + 9]) << 16);
            return Ok((width, height));
        }
        if tag == b"VP8 "
            && payload + 10 <= data.len()
            && data[payload + 3..payload + 6] == [0x9D, 0x01, 0x2A]
        {
            let width = u16::from_le_bytes([data[payload + 6], data[payload + 7]]) as u32 & 0x3FFF;
            let height = u16::from_le_bytes([data[payload + 8], data[payload + 9]]) as u32 & 0x3FFF;
            if width == 0 || height == 0 {
                bail!("webp dimensions are empty");
            }
            return Ok((width, height));
        }
        if tag == b"VP8L" && payload + 5 <= data.len() && data[payload] == 0x2F {
            let bits = u32::from_le_bytes([
                data[payload + 1],
                data[payload + 2],
                data[payload + 3],
                data[payload + 4],
            ]);
            let width = (bits & 0x3FFF) + 1;
            let height = ((bits >> 14) & 0x3FFF) + 1;
            return Ok((width, height));
        }
        let padded = size + (size % 2);
        let Some(next) = payload.checked_add(padded) else {
            break;
        };
        index = next;
    }
    bail!("webp frame size was not found")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_png_jpeg_and_webp_headers() {
        let png = png_bytes(1280, 720);
        assert_eq!(png_size(&png).unwrap(), (1280, 720));

        let jpeg = jpeg_bytes(640, 360);
        assert_eq!(jpeg_size(&jpeg).unwrap(), (640, 360));

        let webp = webp_bytes(1280, 720);
        assert_eq!(webp_size(&webp).unwrap(), (1280, 720));
    }

    #[test]
    fn warns_for_a_tiny_thumbnail_and_accepts_1280x720() {
        let tiny = youtube_thumbnail_warning(
            ImageSize {
                width: 1,
                height: 1,
            },
            80,
        )
        .unwrap();
        assert!(tiny.contains("unsuitable"), "{tiny}");
        assert!(tiny.contains("1x1"), "{tiny}");
        assert!(
            youtube_thumbnail_warning(
                ImageSize {
                    width: 1280,
                    height: 720
                },
                80
            )
            .is_none()
        );
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut encoded = Vec::new();
        let mut encoder = png::Encoder::new(&mut encoded, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let pixels = vec![0_u8; width as usize * height as usize * 3];
        writer.write_image_data(&pixels).unwrap();
        drop(writer);
        encoded
    }

    fn jpeg_bytes(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x0B, 0x08];
        bytes.extend(height.to_be_bytes());
        bytes.extend(width.to_be_bytes());
        bytes.extend([0x01, 0x01, 0x11, 0x00, 0xFF, 0xD9]);
        bytes
    }

    fn webp_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut payload = vec![0_u8; 10];
        let width_m1 = width - 1;
        let height_m1 = height - 1;
        payload[4] = (width_m1 & 0xFF) as u8;
        payload[5] = ((width_m1 >> 8) & 0xFF) as u8;
        payload[6] = ((width_m1 >> 16) & 0xFF) as u8;
        payload[7] = (height_m1 & 0xFF) as u8;
        payload[8] = ((height_m1 >> 8) & 0xFF) as u8;
        payload[9] = ((height_m1 >> 16) & 0xFF) as u8;
        let mut bytes = b"RIFF".to_vec();
        bytes.extend(20_u32.to_le_bytes());
        bytes.extend(b"WEBPVP8X");
        bytes.extend(10_u32.to_le_bytes());
        bytes.extend(payload);
        bytes
    }
}
