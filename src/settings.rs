use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::geometry::clamp01;
use crate::system::{app_folder, log, screenshots_folder};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hotkey {
    pub virtual_key: u16,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// seconds
pub const DELAYS: [u32; 4] = [0, 3, 5, 10];
pub const MIN_GLASS_REFRESH_MILLISECONDS: u32 = 100;
pub const MIN_ANIMATION_SPEED: f32 = 0.25;
pub const MAX_ANIMATION_SPEED: f32 = 3.0;
/// fainter is easy to lose
pub const MIN_PIN_OPACITY: f32 = 0.2;
pub const MAX_BORDER_WIDTH: u32 = 400;
pub const MAX_BORDER_RADIUS: u32 = 200;
pub const MIN_PATTERN_SIZE: u32 = 2;
pub const MAX_PATTERN_SIZE: u32 = 400;

const KEY_NAMES: &[(u16, &str)] = &[
    (0x08, "Backspace"),
    (0x09, "Tab"),
    (0x0D, "Enter"),
    (0x13, "Pause"),
    (0x1B, "Esc"),
    (0x20, "Space"),
    (0x21, "PageUp"),
    (0x22, "PageDown"),
    (0x23, "End"),
    (0x24, "Home"),
    (0x25, "Left"),
    (0x26, "Up"),
    (0x27, "Right"),
    (0x28, "Down"),
    (0x2C, "PrintScreen"),
    (0x2D, "Insert"),
    (0x2E, "Delete"),
    (0x6A, "Num*"),
    (0x6B, "Num+"),
    (0x6D, "Num-"),
    (0x6E, "Num."),
    (0x6F, "Num/"),
    (0x91, "ScrollLock"),
    (0xBA, ";"),
    (0xBB, "="),
    (0xBC, ","),
    (0xBD, "-"),
    (0xBE, "."),
    (0xBF, "/"),
    (0xC0, "`"),
    (0xDB, "["),
    (0xDC, "\\"),
    (0xDD, "]"),
    (0xDE, "'"),
];

pub fn key_name(virtual_key: u16) -> String {
    match virtual_key {
        0x30..=0x39 | 0x41..=0x5A => (virtual_key as u8 as char).to_string(),
        0x60..=0x69 => format!("Num{}", virtual_key - 0x60),
        0x70..=0x87 => format!("F{}", virtual_key - 0x6F),
        _ => KEY_NAMES
            .iter()
            .find(|(code, _)| *code == virtual_key)
            .map_or_else(|| format!("Key{virtual_key}"), |(_, name)| name.to_string()),
    }
}

fn key_from_name(name: &str) -> Option<u16> {
    const LAST_F_KEY: u16 = 24;
    const LAST_DIGIT: u16 = 9;
    let upper = name.to_ascii_uppercase();
    if upper.len() == 1 {
        let first = upper.as_bytes()[0];
        if first.is_ascii_alphanumeric() {
            return Some(first as u16);
        }
    }
    if let Some(number) = upper.strip_prefix('F').and_then(|digits| digits.parse::<u16>().ok()) {
        if (1..=LAST_F_KEY).contains(&number) {
            return Some(0x6F + number);
        }
    }
    if let Some(number) = upper.strip_prefix("NUM").and_then(|digits| digits.parse::<u16>().ok()) {
        if number <= LAST_DIGIT {
            return Some(0x60 + number);
        }
    }
    if let Some(number) = upper.strip_prefix("KEY").and_then(|digits| digits.parse::<u16>().ok()) {
        return Some(number);
    }
    KEY_NAMES.iter().find(|(_, candidate)| candidate.eq_ignore_ascii_case(name)).map(|(code, _)| *code)
}

impl Hotkey {
    pub const NONE: Hotkey = Hotkey { virtual_key: 0, ctrl: false, alt: false, shift: false, win: false };

    pub const fn new(virtual_key: u16, ctrl: bool, alt: bool, shift: bool, win: bool) -> Hotkey {
        Hotkey { virtual_key, ctrl, alt, shift, win }
    }

    pub fn is_set(&self) -> bool {
        self.virtual_key != 0
    }

    pub fn label(&self) -> String {
        String::from(*self)
    }

    pub fn parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".into());
        }
        if self.win {
            parts.push("Win".into());
        }
        if self.alt {
            parts.push("Alt".into());
        }
        if self.shift {
            parts.push("Shift".into());
        }
        if self.virtual_key != 0 {
            parts.push(key_name(self.virtual_key));
        }
        parts
    }
}

impl From<Hotkey> for String {
    fn from(hotkey: Hotkey) -> String {
        hotkey.parts().join("+")
    }
}

impl TryFrom<String> for Hotkey {
    type Error = String;
    fn try_from(text: String) -> Result<Hotkey, String> {
        let mut hotkey = Hotkey::NONE;
        if text.trim().is_empty() {
            return Ok(hotkey);
        }
        // "+" itself can be the key, as in "Ctrl++"
        let mut parts: Vec<&str> = text.split('+').map(|part| part.trim()).collect();
        if text.ends_with("++") {
            parts.retain(|part| !part.is_empty());
            parts.push("=");
        }
        for part in parts.iter().filter(|candidate| !candidate.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "windows" | "super" => hotkey.win = true,
                _ => hotkey.virtual_key = key_from_name(part).ok_or_else(|| format!("unknown key {part}"))?,
            }
        }
        Ok(hotkey)
    }
}

pub fn is_modifier(virtual_key: u16) -> bool {
    matches!(
        VIRTUAL_KEY(virtual_key),
        VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnipMode {
    Rectangle,
    Freeform,
    Window,
    FullScreen,
}

impl SnipMode {
    pub const ALL: [SnipMode; 4] = [SnipMode::Rectangle, SnipMode::Freeform, SnipMode::Window, SnipMode::FullScreen];
    pub fn label(self) -> &'static str {
        match self {
            SnipMode::Rectangle => "Rectangle",
            SnipMode::Freeform => "Freeform",
            SnipMode::Window => "Window",
            SnipMode::FullScreen => "Full screen",
        }
    }
    pub fn icon(self) -> char {
        match self {
            SnipMode::Rectangle => '\u{F407}',
            SnipMode::Freeform => '\u{F408}',
            SnipMode::Window => '\u{F7ED}',
            SnipMode::FullScreen => '\u{E740}',
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ImageFormat {
    Png,
    Jpeg,
    Bmp,
    Tiff,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Tiff => "tiff",
        }
    }
    pub fn from_path(path: &std::path::Path) -> ImageFormat {
        match path.extension().and_then(|extension| extension.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "bmp" => ImageFormat::Bmp,
            "tif" | "tiff" => ImageFormat::Tiff,
            _ => ImageFormat::Png,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PngLevel {
    Fast,
    Balanced,
    Small,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FullScreenScope {
    CurrentMonitor,
    AllMonitors,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WindowMethod {
    Visible,
    Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ThumbnailClick {
    Edit,
    OpenFile,
    Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BorderStyle {
    Solid,
    Gradient,
    Picture,
    Pattern,
}

impl BorderStyle {
    pub const ALL: [BorderStyle; 4] =
        [BorderStyle::Solid, BorderStyle::Gradient, BorderStyle::Picture, BorderStyle::Pattern];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PatternShape {
    Dots,
    Squares,
    Stripes,
    Image,
}

impl PatternShape {
    pub const ALL: [PatternShape; 4] =
        [PatternShape::Dots, PatternShape::Squares, PatternShape::Stripes, PatternShape::Image];
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub run_at_startup: bool,
    pub tray_icon: bool,
    pub sound: bool,
    pub exclude_from_capture: bool,

    pub key_snip: Hotkey,
    pub print_screen: bool,
    pub key_full_screen: Hotkey,
    pub key_window: Hotkey,
    pub key_repeat: Hotkey,
    pub key_text: Hotkey,
    pub key_color: Hotkey,
    pub key_history: Hotkey,
    pub key_pin_clipboard: Hotkey,

    pub mode: SnipMode,
    pub remember_mode: bool,
    pub delay: u32,
    pub include_cursor: bool,
    pub detect_windows: bool,
    pub snap_edges: bool,
    pub adjust_before_capture: bool,
    pub full_screen_scope: FullScreenScope,
    pub window_method: WindowMethod,
    pub magnifier: bool,
    pub magnifier_zoom: u32,
    pub crosshair: bool,
    pub size_label: bool,
    pub dim: f32,

    pub copy: bool,
    pub preview: bool,
    pub preview_seconds: f32,
    pub preview_corner: Corner,
    #[serde(alias = "thumb_click")]
    pub thumbnail_click: ThumbnailClick,
    pub open_editor: bool,
    pub clipboard_file: bool,
    pub scale_to_100: bool,

    pub border: bool,
    pub border_style: BorderStyle,
    pub border_width: u32,
    pub border_color: String,
    pub border_second_color: String,
    pub border_gradient_angle: f32,
    pub border_image: String,
    pub border_pattern: PatternShape,
    pub border_pattern_size: u32,
    pub border_pattern_gap: u32,
    pub border_pattern_tilt: f32,
    pub border_pattern_opacity: f32,
    pub border_pattern_stagger: bool,
    pub border_radius: u32,
    pub border_shadow: f32,

    pub auto_save: bool,
    #[serde(alias = "save_dir")]
    pub save_directory: String,
    pub file_name: String,
    pub format: ImageFormat,
    pub jpeg_quality: u32,
    pub png_level: PngLevel,
    pub month_folders: bool,

    pub history: bool,
    pub history_limit: u32,
    pub history_days: u32,

    pub theme: Theme,
    pub accent: String,
    pub glass_frost: f32,
    pub glass_tint: f32,
    pub glass_refraction: f32,
    pub glass_saturation: f32,
    pub glass_live: bool,
    #[serde(alias = "glass_refresh_ms")]
    pub glass_refresh_milliseconds: u32,
    pub reduce_transparency: bool,
    pub animations: bool,
    pub animation_speed: f32,

    pub editor_tool: String,
    pub editor_color: String,
    pub editor_width: f32,
    pub editor_font_size: f32,
    pub external_editor: String,
    pub editor_close_on_copy: bool,

    pub ocr_language: String,
    pub ocr_line_breaks: bool,

    pub pin_opacity: f32,
    pub pin_shadow: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            run_at_startup: true,
            tray_icon: true,
            sound: false,
            exclude_from_capture: true,

            key_snip: Hotkey::new(b'S' as u16, false, false, true, true),
            print_screen: true,
            key_full_screen: Hotkey::NONE,
            key_window: Hotkey::NONE,
            key_repeat: Hotkey::NONE,
            key_text: Hotkey::new(b'T' as u16, false, false, true, true),
            key_color: Hotkey::NONE,
            key_history: Hotkey::NONE,
            key_pin_clipboard: Hotkey::NONE,

            mode: SnipMode::Rectangle,
            remember_mode: true,
            delay: 0,
            include_cursor: false,
            detect_windows: true,
            snap_edges: true,
            adjust_before_capture: false,
            full_screen_scope: FullScreenScope::CurrentMonitor,
            window_method: WindowMethod::Visible,
            magnifier: true,
            magnifier_zoom: 8,
            crosshair: true,
            size_label: true,
            dim: 0.45,

            copy: true,
            preview: true,
            preview_seconds: 6.0,
            preview_corner: Corner::BottomRight,
            thumbnail_click: ThumbnailClick::Edit,
            open_editor: false,
            clipboard_file: false,
            scale_to_100: false,

            border: false,
            border_style: BorderStyle::Solid,
            border_width: 1,
            border_color: "#7F7F7F".into(),
            border_second_color: "#0A84FF".into(),
            border_gradient_angle: 45.0,
            border_image: String::new(),
            border_pattern: PatternShape::Dots,
            border_pattern_size: 12,
            border_pattern_gap: 12,
            border_pattern_tilt: 0.0,
            border_pattern_opacity: 1.0,
            border_pattern_stagger: true,
            border_radius: 0,
            border_shadow: 0.0,

            auto_save: false,
            save_directory: String::new(),
            file_name: "Snip {date} {time}".into(),
            format: ImageFormat::Png,
            jpeg_quality: 92,
            png_level: PngLevel::Balanced,
            month_folders: false,

            history: true,
            history_limit: 500,
            history_days: 60,

            theme: Theme::System,
            accent: String::new(),
            glass_frost: 0.5,
            glass_tint: 0.5,
            glass_refraction: 0.5,
            glass_saturation: 0.5,
            glass_live: true,
            glass_refresh_milliseconds: 750,
            reduce_transparency: false,
            animations: true,
            animation_speed: 1.0,

            editor_tool: "pen".into(),
            editor_color: "#FF4D4D".into(),
            editor_width: 4.0,
            editor_font_size: 28.0,
            external_editor: String::new(),
            editor_close_on_copy: false,

            ocr_language: String::new(),
            ocr_line_breaks: true,

            pin_opacity: 1.0,
            pin_shadow: true,
        }
    }
}

pub fn path() -> PathBuf {
    app_folder().join("settings.toml")
}

pub fn broken_path() -> PathBuf {
    path().with_extension("broken.toml")
}

/// the first version's settings
pub fn v1_path() -> PathBuf {
    app_folder().join("config.txt")
}

impl Settings {
    pub fn load() -> Settings {
        match std::fs::read_to_string(path()) {
            Ok(text) => match toml::from_str::<Settings>(&text) {
                Ok(settings) => settings.clamped(),
                Err(error) => {
                    log(&format!("settings.toml unreadable, using defaults: {error}"));
                    let _ = std::fs::copy(path(), broken_path());
                    Settings::default()
                }
            },
            Err(_) => {
                let settings = Settings::from_v1();
                settings.save();
                settings
            }
        }
    }

    fn from_v1() -> Settings {
        let mut settings = Settings::default();
        if let Ok(text) = std::fs::read_to_string(v1_path()) {
            for line in text.lines() {
                let Some((key, value)) = line.split_once('=') else { continue };
                match key.trim() {
                    "printscreen" => settings.print_screen = matches!(value.trim(), "on" | "true" | "1"),
                    "savedir" if !value.trim().is_empty() => {
                        settings.save_directory = value.trim().to_string();
                        settings.auto_save = true;
                    }
                    _ => {}
                }
            }
        }
        settings
    }

    pub fn glass_refresh(&self) -> Duration {
        Duration::from_millis(self.glass_refresh_milliseconds.max(MIN_GLASS_REFRESH_MILLISECONDS) as u64)
    }

    /// ranges for hand edits
    fn clamped(mut self) -> Settings {
        const MAX_DIM: f32 = 0.9;
        const MIN_PREVIEW_SECONDS: f32 = 1.0;
        const MAX_PREVIEW_SECONDS: f32 = 60.0;
        const MIN_JPEG_QUALITY: u32 = 10;
        const MAX_JPEG_QUALITY: u32 = 100;
        const MIN_MAGNIFIER_ZOOM: u32 = 2;
        const MAX_MAGNIFIER_ZOOM: u32 = 24;
        const FULL_TURN_DEGREES: f32 = 360.0;
        const MAX_TILT_DEGREES: f32 = 90.0;
        const MAX_GLASS_REFRESH_MILLISECONDS: u32 = 10_000;
        const MAX_EDITOR_WIDTH: f32 = 64.0;
        self.dim = self.dim.clamp(0.0, MAX_DIM);
        self.preview_seconds = self.preview_seconds.clamp(MIN_PREVIEW_SECONDS, MAX_PREVIEW_SECONDS);
        self.jpeg_quality = self.jpeg_quality.clamp(MIN_JPEG_QUALITY, MAX_JPEG_QUALITY);
        self.magnifier_zoom = self.magnifier_zoom.clamp(MIN_MAGNIFIER_ZOOM, MAX_MAGNIFIER_ZOOM);
        self.border_width = self.border_width.min(MAX_BORDER_WIDTH);
        self.border_gradient_angle = self.border_gradient_angle.rem_euclid(FULL_TURN_DEGREES);
        self.border_pattern_size = self.border_pattern_size.clamp(MIN_PATTERN_SIZE, MAX_PATTERN_SIZE);
        self.border_pattern_gap = self.border_pattern_gap.min(MAX_PATTERN_SIZE);
        self.border_pattern_tilt = self.border_pattern_tilt.clamp(-MAX_TILT_DEGREES, MAX_TILT_DEGREES);
        self.border_pattern_opacity = clamp01(self.border_pattern_opacity);
        self.border_radius = self.border_radius.min(MAX_BORDER_RADIUS);
        self.border_shadow = clamp01(self.border_shadow);
        self.animation_speed = self.animation_speed.clamp(MIN_ANIMATION_SPEED, MAX_ANIMATION_SPEED);
        self.glass_refresh_milliseconds = self.glass_refresh_milliseconds.min(MAX_GLASS_REFRESH_MILLISECONDS);
        self.pin_opacity = self.pin_opacity.clamp(MIN_PIN_OPACITY, 1.0);
        self.editor_width = self.editor_width.clamp(1.0, MAX_EDITOR_WIDTH);
        self
    }

    pub fn save(&self) {
        match toml::to_string_pretty(self) {
            Ok(text) => {
                let staged = path().with_extension("tmp");
                if std::fs::write(&staged, text).is_ok() {
                    let _ = std::fs::rename(&staged, path());
                }
            }
            Err(error) => log(&format!("settings not saved: {error}")),
        }
    }

    pub fn save_folder(&self) -> PathBuf {
        if self.save_directory.trim().is_empty() {
            screenshots_folder()
        } else {
            PathBuf::from(self.save_directory.trim())
        }
    }

    pub fn modified() -> Option<std::time::SystemTime> {
        std::fs::metadata(path()).and_then(|metadata| metadata.modified()).ok()
    }
}
