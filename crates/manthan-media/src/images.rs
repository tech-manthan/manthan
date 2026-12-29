//! Images: decode (png, jpeg, gif, webp), downscale to the longest side allowed, and encode as
//! PNG or JPEG under a byte budget the providers accept.
//!
//! Decoding has allocation and size limits, so a small file that claims a huge canvas (a
//! decompression bomb) is refused instead of filling memory.

use std::io::Cursor;

use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageFormat, ImageReader, Limits};

use crate::{MediaError, Part};

/// Most bytes of one encoded image (providers accept about 5 MB of base64; this leaves room).
pub const MAX_IMAGE_BYTES: usize = 3_750_000;

/// Largest width or height decoded.
const MAX_DIMENSION: u32 = 20_000;

/// Most memory one decode may allocate.
const MAX_ALLOC: u64 = 512 * 1024 * 1024;

/// JPEG quality for photos and frames.
const JPEG_QUALITY: u8 = 85;

/// An image ready for the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// `image/png` or `image/jpeg`.
    pub media_type: &'static str,
    /// Encoded bytes.
    pub bytes: Vec<u8>,
    /// Size sent.
    pub width: u32,
    /// Size sent.
    pub height: u32,
    /// Size of the original.
    pub original: (u32, u32),
}

impl Prepared {
    /// The image as a [`Part::Image`].
    #[must_use]
    pub fn into_part(self, label: impl Into<String>) -> Part {
        Part::Image {
            media_type: self.media_type.to_owned(),
            data: base64::engine::general_purpose::STANDARD.encode(&self.bytes),
            label: label.into(),
        }
    }

    /// "1024×768" or "1024×768, resized from 4000×3000".
    #[must_use]
    pub fn size_note(&self) -> String {
        if (self.width, self.height) == self.original {
            format!("{}×{}", self.width, self.height)
        } else {
            format!(
                "{}×{}, resized from {}×{}",
                self.width, self.height, self.original.0, self.original.1
            )
        }
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOC);
    limits
}

/// The `image/...` type of encoded bytes, from their first bytes.
#[must_use]
pub fn sniff_media_type(bytes: &[u8]) -> Option<&'static str> {
    match image::guess_format(bytes).ok()? {
        ImageFormat::Png => Some("image/png"),
        ImageFormat::Jpeg => Some("image/jpeg"),
        ImageFormat::Gif => Some("image/gif"),
        ImageFormat::WebP => Some("image/webp"),
        _ => None,
    }
}

/// Decodes `bytes` (png, jpeg, gif — first frame — or webp).
///
/// # Errors
/// `Unsupported` for another format, `Invalid` for a damaged or oversized image.
pub fn decode(bytes: &[u8]) -> Result<(DynamicImage, ImageFormat), MediaError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| MediaError::Invalid(format!("image: {e}")))?;
    let format = reader
        .format()
        .filter(|f| {
            matches!(
                f,
                ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
            )
        })
        .ok_or_else(|| {
            MediaError::Unsupported("image format (png, jpeg, gif and webp are read)".to_owned())
        })?;
    reader.limits(limits());
    let image = reader
        .decode()
        .map_err(|e| MediaError::Invalid(format!("image: {e}")))?;
    Ok((image, format))
}

/// `bytes` as an image whose longest side is at most `max_side` and whose encoding is at most
/// [`MAX_IMAGE_BYTES`]. PNG and JPEG already within both limits are sent unchanged.
///
/// # Errors
/// As [`decode`]; `Invalid` when no size fits the byte budget.
pub fn prepare(bytes: &[u8], max_side: u32) -> Result<Prepared, MediaError> {
    let (image, format) = decode(bytes)?;
    let original = (image.width(), image.height());
    let max_side = max_side.max(16);
    if original.0.max(original.1) <= max_side && bytes.len() <= MAX_IMAGE_BYTES {
        match format {
            ImageFormat::Png => {
                return Ok(Prepared {
                    media_type: "image/png",
                    bytes: bytes.to_vec(),
                    width: original.0,
                    height: original.1,
                    original,
                });
            }
            ImageFormat::Jpeg => {
                return Ok(Prepared {
                    media_type: "image/jpeg",
                    bytes: bytes.to_vec(),
                    width: original.0,
                    height: original.1,
                    original,
                });
            }
            _ => {}
        }
    }
    let photo = format == ImageFormat::Jpeg;
    let mut prepared = fit(&image, max_side, photo)?;
    prepared.original = original;
    Ok(prepared)
}

/// `image` (a page render, a frame, a decoded picture) scaled to `max_side` and encoded:
/// JPEG when `photo` (or when PNG would be too large), PNG otherwise.
///
/// # Errors
/// `Invalid` when no size fits the byte budget.
pub fn fit(image: &DynamicImage, max_side: u32, photo: bool) -> Result<Prepared, MediaError> {
    let original = (image.width(), image.height());
    if original.0 == 0 || original.1 == 0 {
        return Err(MediaError::Invalid("the image is empty".to_owned()));
    }
    let mut side = max_side.max(16).min(original.0.max(original.1));
    for _ in 0..6 {
        let scaled = if original.0.max(original.1) > side {
            image.resize(side, side, FilterType::Triangle)
        } else {
            image.clone()
        };
        let (width, height) = (scaled.width(), scaled.height());
        if !photo {
            let png = encode_png(&scaled)?;
            if png.len() <= MAX_IMAGE_BYTES {
                return Ok(Prepared {
                    media_type: "image/png",
                    bytes: png,
                    width,
                    height,
                    original,
                });
            }
        }
        let jpeg = encode_jpeg(&scaled)?;
        if jpeg.len() <= MAX_IMAGE_BYTES {
            return Ok(Prepared {
                media_type: "image/jpeg",
                bytes: jpeg,
                width,
                height,
                original,
            });
        }
        side = side * 3 / 4;
    }
    Err(MediaError::Invalid(
        "the image does not fit the size limit even when scaled down".to_owned(),
    ))
}

fn encode_png(image: &DynamicImage) -> Result<Vec<u8>, MediaError> {
    let mut out = Cursor::new(Vec::new());
    image
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| MediaError::Invalid(format!("encoding PNG: {e}")))?;
    Ok(out.into_inner())
}

fn encode_jpeg(image: &DynamicImage) -> Result<Vec<u8>, MediaError> {
    let mut out = Vec::new();
    let rgb = image.to_rgb8();
    JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY)
        .encode_image(&rgb)
        .map_err(|e| MediaError::Invalid(format!("encoding JPEG: {e}")))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let img = RgbaImage::from_fn(width, height, |x, y| {
            Rgba([
                u8::try_from(x % 256).unwrap_or(0),
                u8::try_from(y % 256).unwrap_or(0),
                90,
                255,
            ])
        });
        encode_png(&DynamicImage::ImageRgba8(img)).unwrap()
    }

    #[test]
    fn small_png_and_jpeg_pass_unchanged() {
        let bytes = png(40, 30);
        let p = prepare(&bytes, 1568).unwrap();
        assert_eq!((p.media_type, p.width, p.height), ("image/png", 40, 30));
        assert_eq!(p.bytes, bytes);
        assert_eq!(p.size_note(), "40×30");
        let jpeg = encode_jpeg(&DynamicImage::ImageRgb8(RgbImage::from_pixel(
            8,
            8,
            Rgb([1, 2, 3]),
        )))
        .unwrap();
        let p = prepare(&jpeg, 1568).unwrap();
        assert_eq!(p.media_type, "image/jpeg");
        assert_eq!(p.bytes, jpeg);
        assert_eq!(sniff_media_type(&jpeg), Some("image/jpeg"));
    }

    #[test]
    fn large_images_are_scaled_to_the_longest_side() {
        let p = prepare(&png(400, 100), 200).unwrap();
        assert_eq!((p.width, p.height), (200, 50));
        assert_eq!(p.original, (400, 100));
        assert_eq!(p.size_note(), "200×50, resized from 400×100");
        let (decoded, _) = decode(&p.bytes).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (200, 50));
    }

    #[test]
    fn gif_and_webp_are_reencoded_as_png() {
        let img = DynamicImage::ImageRgba8(RgbaImage::from_pixel(10, 6, Rgba([200, 10, 10, 255])));
        let mut gif = Cursor::new(Vec::new());
        img.write_to(&mut gif, ImageFormat::Gif).unwrap();
        let p = prepare(gif.get_ref(), 1568).unwrap();
        assert_eq!((p.media_type, p.width, p.height), ("image/png", 10, 6));
        let mut webp = Cursor::new(Vec::new());
        img.write_to(&mut webp, ImageFormat::WebP).unwrap();
        assert_eq!(sniff_media_type(webp.get_ref()), Some("image/webp"));
        let p = prepare(webp.get_ref(), 1568).unwrap();
        assert_eq!(p.media_type, "image/png");
    }

    #[test]
    fn damaged_and_foreign_bytes_are_errors() {
        let mut bytes = png(20, 20);
        bytes.truncate(40);
        assert!(matches!(prepare(&bytes, 100), Err(MediaError::Invalid(_))));
        assert!(matches!(
            prepare(b"BM\0\0 not an image we read", 100),
            Err(MediaError::Invalid(_) | MediaError::Unsupported(_))
        ));
        assert!(prepare(b"", 100).is_err());
    }

    #[test]
    fn a_claimed_huge_canvas_is_refused() {
        // A PNG header claiming 100000 x 100000 pixels, with no data.
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&100_000u32.to_be_bytes());
        bytes.extend_from_slice(&100_000u32.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        let crc = [0u8; 4];
        bytes.extend_from_slice(&crc);
        assert!(matches!(prepare(&bytes, 100), Err(MediaError::Invalid(_))));
    }

    #[test]
    fn noisy_images_fall_back_to_jpeg_under_the_byte_budget() {
        // Random-looking pixels compress badly as PNG.
        let mut state = 12345u32;
        let img = RgbImage::from_fn(1500, 1500, |_, _| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let [a, b, c, _] = state.to_le_bytes();
            Rgb([a, b, c])
        });
        let p = fit(&DynamicImage::ImageRgb8(img), 1500, false).unwrap();
        assert!(p.bytes.len() <= MAX_IMAGE_BYTES);
        assert_eq!(p.media_type, "image/jpeg");
    }
}
