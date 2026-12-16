use windows::core::HSTRING;
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::image::{Image, BYTES_PER_PIXEL};

/// when the engine doesnt say, and a floor
const FALLBACK_MAX_DIMENSION: u32 = 2600;
const LOWEST_MAX_DIMENSION: u32 = 100;
const SMALL_IMAGE: u32 = 900;

/// (tag, name)
pub fn languages() -> Vec<(String, String)> {
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else { return Vec::new() };
    list.into_iter()
        .filter_map(|language| {
            Some((language.LanguageTag().ok()?.to_string_lossy(), language.DisplayName().ok()?.to_string_lossy()))
        })
        .collect()
}

pub fn recognize(image: &Image, language: &str, line_breaks: bool) -> Result<String, String> {
    let engine = if language.is_empty() {
        OcrEngine::TryCreateFromUserProfileLanguages()
    } else {
        Language::CreateLanguage(&HSTRING::from(language))
            .and_then(|language| OcrEngine::TryCreateFromLanguage(&language))
    }
    .map_err(|_| "no text recognition language is installed".to_string())?;

    // small text reads better a bit larger
    let max = OcrEngine::MaxImageDimension().unwrap_or(FALLBACK_MAX_DIMENSION).max(LOWEST_MAX_DIMENSION);
    let longest = image.width.max(image.height);
    let scaled;
    let source = if longest < SMALL_IMAGE && longest * 2 <= max {
        scaled = grow2(image);
        &scaled
    } else if longest > max {
        let scale = max as f32 / longest as f32;
        scaled =
            image.resize(((image.width as f32 * scale) as u32).max(1), ((image.height as f32 * scale) as u32).max(1));
        &scaled
    } else {
        image
    };

    let run = || -> windows::core::Result<String> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&source.pixels)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            source.width as i32,
            source.height as i32,
            BitmapAlphaMode::Premultiplied,
        )?;
        let result = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut lines = Vec::new();
        for line in result.Lines()? {
            lines.push(line.Text()?.to_string_lossy());
        }
        Ok(lines.join(if line_breaks { "\r\n" } else { " " }))
    };
    run().map_err(|error| format!("text recognition failed: {}", error.message()))
}

fn grow2(image: &Image) -> Image {
    let mut out = Image::new(image.width * 2, image.height * 2);
    for y in 0..out.height as usize {
        for x in 0..out.width as usize {
            let source_index = ((y / 2) * image.width as usize + x / 2) * BYTES_PER_PIXEL;
            let target_index = (y * out.width as usize + x) * BYTES_PER_PIXEL;
            out.pixels[target_index..target_index + BYTES_PER_PIXEL]
                .copy_from_slice(&image.pixels[source_index..source_index + BYTES_PER_PIXEL]);
        }
    }
    out
}
