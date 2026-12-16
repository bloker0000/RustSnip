use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use windows::core::{BOOL, PCWSTR};
use windows::Win32::Graphics::DirectWrite::*;

use crate::system::wide;

pub mod weight {
    pub const REGULAR: u16 = 400;
    pub const SEMIBOLD: u16 = 600;
    pub const BOLD: u16 = 700;
}

const SIZE_KEY_STEPS: f32 = 100.0;
const WIDTH_KEY_STEPS: f32 = 4.0;
pub const UNLIMITED_LENGTH: f32 = 100_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Font {
    Ui,
    Display,
    Icons,
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font: Font,
    pub size: f32,
    pub weight: u16,
    pub align: Align,
}

impl TextStyle {
    pub const fn new(size: f32) -> TextStyle {
        TextStyle { font: Font::Ui, size, weight: weight::REGULAR, align: Align::Left }
    }
    pub const fn weight(mut self, weight: u16) -> TextStyle {
        self.weight = weight;
        self
    }
    pub const fn center(mut self) -> TextStyle {
        self.align = Align::Center;
        self
    }
    pub const fn right(mut self) -> TextStyle {
        self.align = Align::Right;
        self
    }
    pub const fn font(mut self, font: Font) -> TextStyle {
        self.font = font;
        self
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FormatKey {
    font: Font,
    size: u32,
    weight: u16,
    align: Align,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    text: String,
    format: FormatKey,
    max_width: u32,
}

pub struct Layout {
    pub layout: IDWriteTextLayout,
    pub width: f32,
    pub height: f32,
}

const CACHE_LIMIT: usize = 6000;

pub struct Text {
    dwrite: IDWriteFactory,
    families: RefCell<HashMap<Font, Vec<u16>>>,
    formats: RefCell<HashMap<FormatKey, IDWriteTextFormat>>,
    layouts: RefCell<HashMap<LayoutKey, Rc<Layout>>>,
}

impl Text {
    pub fn new(dwrite: IDWriteFactory) -> Text {
        Text {
            dwrite,
            families: RefCell::new(HashMap::new()),
            formats: RefCell::new(HashMap::new()),
            layouts: RefCell::new(HashMap::new()),
        }
    }

    fn has_family(&self, name: &str) -> bool {
        unsafe {
            let mut collection = None;
            if self.dwrite.GetSystemFontCollection(&mut collection, false).is_err() {
                return false;
            }
            let Some(collection) = collection else { return false };
            let mut index = 0;
            let mut exists = BOOL(0);
            let name = wide(name);
            collection.FindFamilyName(PCWSTR(name.as_ptr()), &mut index, &mut exists).is_ok() && exists.as_bool()
        }
    }

    /// windows 10 has no segoe ui variable or fluent icons
    fn family(&self, font: Font) -> Vec<u16> {
        if let Some(family) = self.families.borrow().get(&font) {
            return family.clone();
        }
        let choices: &[&str] = match font {
            Font::Ui => &["Segoe UI Variable Text", "Segoe UI"],
            Font::Display => &["Segoe UI Variable Display", "Segoe UI"],
            Font::Icons => &["Segoe Fluent Icons", "Segoe MDL2 Assets"],
            Font::Mono => &["Cascadia Mono", "Consolas"],
        };
        let name = choices.iter().find(|candidate| self.has_family(candidate)).unwrap_or(&choices[choices.len() - 1]);
        let wide_name = wide(name);
        self.families.borrow_mut().insert(font, wide_name.clone());
        wide_name
    }

    fn format(&self, key: &FormatKey) -> Option<IDWriteTextFormat> {
        if let Some(format) = self.formats.borrow().get(key) {
            return Some(format.clone());
        }
        let family = self.family(key.font);
        let locale = wide("en-us");
        let format = unsafe {
            let format = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT(key.weight as i32),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    key.size as f32 / SIZE_KEY_STEPS,
                    PCWSTR(locale.as_ptr()),
                )
                .ok()?;
            let _ = format.SetTextAlignment(match key.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            if let Ok(sign) = self.dwrite.CreateEllipsisTrimmingSign(&format) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = format.SetTrimming(&trimming, &sign);
            }
            format
        };
        self.formats.borrow_mut().insert(key.clone(), format.clone());
        Some(format)
    }

    pub fn layout(&self, text: &str, style: &TextStyle, max_width: f32) -> Option<Rc<Layout>> {
        let format_key = FormatKey {
            font: style.font,
            size: (style.size * SIZE_KEY_STEPS) as u32,
            weight: style.weight,
            align: style.align,
        };
        let max_width = max_width.clamp(0.0, UNLIMITED_LENGTH);
        let key = LayoutKey {
            text: text.to_string(),
            format: format_key.clone(),
            max_width: (max_width * WIDTH_KEY_STEPS) as u32,
        };
        if let Some(cached) = self.layouts.borrow().get(&key) {
            return Some(cached.clone());
        }
        let format = self.format(&format_key)?;
        let chars: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.dwrite.CreateTextLayout(&chars, &format, max_width, UNLIMITED_LENGTH).ok()? };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics).ok()? };
        let entry = Rc::new(Layout { layout, width: metrics.widthIncludingTrailingWhitespace, height: metrics.height });
        let mut layouts = self.layouts.borrow_mut();
        if layouts.len() > CACHE_LIMIT {
            layouts.clear();
        }
        layouts.insert(key, entry.clone());
        Some(entry)
    }

    pub fn size(&self, text: &str, style: &TextStyle, max_width: f32) -> (f32, f32) {
        self.layout(text, style, max_width).map_or((0.0, 0.0), |layout| (layout.width, layout.height))
    }

    pub fn caret_x(&self, layout: &Layout, utf16_position: u32) -> f32 {
        let mut x = 0.0;
        let mut y = 0.0;
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = layout.layout.HitTestTextPosition(utf16_position, false, &mut x, &mut y, &mut metrics);
        }
        x
    }

    pub fn hit(&self, layout: &Layout, x: f32) -> u32 {
        let mut trailing = BOOL(0);
        let mut inside = BOOL(0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        unsafe {
            let _ = layout.layout.HitTestPoint(x, 1.0, &mut trailing, &mut inside, &mut metrics);
        }
        metrics.textPosition + if trailing.as_bool() { metrics.length } else { 0 }
    }
}
