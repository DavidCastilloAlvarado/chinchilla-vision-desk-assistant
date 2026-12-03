//! Read the screenshot the operating system put on the clipboard.
//!
//! Every desktop already has a screenshot tool that copies to the clipboard:
//! `⌘⌃⇧4` on macOS, `Win+Shift+S` on Windows, and the "copy to clipboard"
//! option of GNOME/KDE screenshot tools on Linux. Chinchilla never captures
//! the screen itself, so it needs no portal, no overlay and no permissions.

use std::io::Cursor;
use std::path::Path;

use arboard::Clipboard;
use image::{DynamicImage, ImageFormat, RgbImage};

#[derive(Clone)]
pub struct ImageAsset {
    /// Normalised PNG, exactly what goes to the model.
    pub png: Vec<u8>,
    /// RGB pixels used for the preview texture.
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl ImageAsset {
    pub fn from_rgba(width: u32, height: u32, rgba: &[u8], max_side: u32) -> Result<Self, String> {
        if width == 0 || height == 0 {
            return Err("the clipboard image is empty".into());
        }
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "the clipboard image is too large".to_string())?;
        if rgba.len() < expected {
            return Err("the clipboard image is truncated".into());
        }
        let rgba_image = image::RgbaImage::from_raw(width, height, rgba[..expected].to_vec())
            .ok_or_else(|| "the clipboard image has an invalid size".to_string())?;
        let rgb = DynamicImage::ImageRgba8(rgba_image).to_rgb8();
        Self::from_rgb(rgb, max_side)
    }

    pub fn from_png(png: Vec<u8>) -> Result<Self, String> {
        let decoded = image::load_from_memory_with_format(&png, ImageFormat::Png)
            .map_err(|error| format!("cannot decode the saved image: {error}"))?;
        let rgb = decoded.to_rgb8();
        Ok(Self {
            width: rgb.width(),
            height: rgb.height(),
            rgb: rgb.into_raw(),
            png,
        })
    }

    pub fn from_file(path: &Path, max_side: u32) -> Result<Self, String> {
        let decoded = image::open(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        Self::from_rgb(decoded.to_rgb8(), max_side)
    }

    fn from_rgb(rgb: RgbImage, max_side: u32) -> Result<Self, String> {
        let (width, height) = fit(rgb.width(), rgb.height(), max_side);
        let resized = if (width, height) != (rgb.width(), rgb.height()) {
            image::imageops::resize(&rgb, width, height, image::imageops::FilterType::Lanczos3)
        } else {
            rgb
        };
        let mut png = Vec::new();
        DynamicImage::ImageRgb8(resized.clone())
            .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .map_err(|error| format!("cannot encode the screenshot: {error}"))?;
        Ok(Self {
            width,
            height,
            rgb: resized.into_raw(),
            png,
        })
    }
}

/// What happened when the paste button was pressed.
pub enum Paste {
    Image(ImageAsset),
    Empty,
    Error(String),
}

pub fn paste(max_side: u32) -> Paste {
    let mut clipboard = match Clipboard::new() {
        Ok(clipboard) => clipboard,
        Err(error) => return Paste::Error(format!("Clipboard unavailable: {error}")),
    };

    match clipboard.get_image() {
        Ok(image) => match ImageAsset::from_rgba(
            image.width as u32,
            image.height as u32,
            image.bytes.as_ref(),
            max_side,
        ) {
            Ok(asset) => return Paste::Image(asset),
            Err(error) => return Paste::Error(error),
        },
        Err(arboard::Error::ContentNotAvailable) => {}
        Err(arboard::Error::ClipboardOccupied) => {
            return Paste::Error("The clipboard is busy. Try again in a moment.".into())
        }
        Err(error) => return Paste::Error(format!("Cannot read the clipboard: {error}")),
    }

    // Some screenshot tools copy the *path* of the new file instead of its
    // pixels. Accepting that costs three lines and saves the user a step.
    if let Ok(text) = clipboard.get_text() {
        let candidate = text.trim().trim_start_matches("file://");
        let path = Path::new(candidate);
        if path.is_file() {
            if let Ok(asset) = ImageAsset::from_file(path, max_side) {
                return Paste::Image(asset);
            }
        }
        if !candidate.is_empty() {
            return Paste::Empty;
        }
    }
    Paste::Empty
}

/// Scale down to `max_side`, preserving the aspect ratio. Never upscales.
pub fn fit(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    let longest = width.max(height);
    if longest <= max_side || longest == 0 {
        return (width.max(1), height.max(1));
    }
    let scale = max_side as f32 / longest as f32;
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_never_upscales_and_keeps_ratio() {
        assert_eq!(fit(800, 600, 1400), (800, 600));
        assert_eq!(fit(2800, 1400, 1400), (1400, 700));
        assert_eq!(fit(100, 400, 200), (50, 200));
    }

    #[test]
    fn rgba_round_trips_through_png() {
        let rgba = vec![255u8; 4 * 4 * 2]; // 4x2 white
        let asset = ImageAsset::from_rgba(4, 2, &rgba, 1400).unwrap();
        assert_eq!((asset.width, asset.height), (4, 2));
        let again = ImageAsset::from_png(asset.png.clone()).unwrap();
        assert_eq!((again.width, again.height), (4, 2));
        assert_eq!(again.rgb, vec![255u8; 3 * 4 * 2]);
    }
}
