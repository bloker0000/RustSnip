use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{HWND, RECT};

use crate::app::{Command, Context};
use crate::editor;
use crate::frame;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::ImageOptions;
use crate::graphics::text::weight;
use crate::graphics::texture::Texture;
use crate::image::{Image, ALPHA, BYTES_PER_PIXEL};
use crate::settings::*;
use crate::system::log_path;
use crate::ui::color_picker::{self, Picked, Ring};
use crate::ui::widgets::{self, icon, FieldOptions, Kind};
use crate::ui::{id, sub, theme, Id, Ui};
use crate::window::{Event, Style, Window, WindowOptions};

const SIDE_WIDTH: f32 = 240.0;
const PAGE_TAB_HEIGHT: f32 = 36.0;
const ROW_HEIGHT: f32 = 68.0;
const ROW_PADDING: f32 = 16.0;
const FIELD_WIDTH: f32 = 280.0;
const MAX_WIDTH: f32 = 880.0;
const SWATCH: f32 = 28.0;
const HEX_WIDTH: f32 = 96.0;
const SWATCHES_GAP: f32 = 8.0;
/// the swatches and the rainbow dot
const COLOR_WIDTH: f32 = (SWATCHES.len() + 1) as f32 * SWATCH + SWATCHES_GAP + HEX_WIDTH;
const SWATCH_HIT: f32 = 24.0;
const SWATCH_DOT: f32 = 22.0;
const SWATCH_DOT_RADIUS: f32 = SWATCH_DOT * 0.5;
const BUTTON_WIDTH: f32 = 120.0;
const STATE_GAP: f32 = 12.0;
const HISTORY_LIMITS: [u32; 6] = [100, 250, 500, 1000, 2500, 0];
const HISTORY_DAYS: [u32; 5] = [7, 30, 60, 365, 0];

pub mod page {
    pub const GENERAL: usize = 0;
    pub const SHORTCUTS: usize = 1;
    pub const SNIPPING: usize = 2;
    pub const AFTER_A_SNIP: usize = 3;
    pub const BORDER: usize = 4;
    pub const SAVING: usize = 5;
    pub const HISTORY: usize = 6;
    pub const APPEARANCE: usize = 7;
    pub const EDITOR: usize = 8;
    pub const TEXT_RECOGNITION: usize = 9;
    pub const ABOUT: usize = 10;
}

/// same order as hook::Action::ALL
pub mod shortcut {
    pub const SNIP: usize = 0;
    pub const FULL_SCREEN: usize = 1;
    pub const WINDOW: usize = 2;
    pub const REPEAT: usize = 3;
    pub const TEXT: usize = 4;
    pub const COLOR: usize = 5;
    pub const HISTORY: usize = 6;
    pub const PIN_CLIPBOARD: usize = 7;
}

const PAGES: &[(&str, char)] = &[
    ("General", icon::SETTINGS),
    ("Shortcuts", icon::KEYBOARD),
    ("Snipping", icon::CLIPPING),
    ("After a snip", icon::CHECKBOX),
    ("Border", icon::PICTURE),
    ("Saving", icon::SAVE),
    ("History", icon::HISTORY),
    ("Appearance", icon::PERSONALIZE),
    ("Editor", icon::EDIT),
    ("Text recognition", icon::TEXT),
    ("About", icon::INFO),
];
#[cfg(feature = "preview")]
pub const PAGE_COUNT: usize = PAGES.len();

type Get<T> = fn(&Settings) -> T;
type Set<T> = fn(&mut Settings, T);

enum Control {
    Toggle(Get<bool>, Set<bool>),
    Choice(&'static [&'static str], Get<usize>, Set<usize>),
    Slider { min: f32, max: f32, step: f32, get: Get<f32>, set: Set<f32>, format: fn(f32) -> String },
    Text(&'static str, Get<String>, Set<String>),
    Pixels { min: u32, max: u32, get: Get<u32>, set: Set<u32> },
    Hotkey(usize),
    Folder,
    Executable,
    BorderImage,
    Color(Get<String>, Set<String>),
    Ocr,
    Accent,
    Button(&'static str, ButtonAction),
}

#[derive(Clone, Copy, PartialEq)]
enum ButtonAction {
    OpenHistoryFolder,
    OpenLog,
    OpenSettingsFile,
    Reset,
    RemoveEverything,
}

struct Row {
    page: usize,
    title: &'static str,
    description: &'static str,
    control: Control,
    shown: Option<Get<bool>>,
}

impl Row {
    fn when(mut self, shown: Get<bool>) -> Row {
        self.shown = Some(shown);
        self
    }
}

const fn row(page: usize, title: &'static str, description: &'static str, control: Control) -> Row {
    Row { page, title, description, control, shown: None }
}

const fn hotkey_row(slot: usize) -> Row {
    row(page::SHORTCUTS, HOTKEYS[slot].0, HOTKEYS[slot].1, Control::Hotkey(slot))
}

pub const HOTKEYS: [(&str, &str); 8] = [
    ("Snip", "Opens the overlay to pick an area, window or screen"),
    ("Snip the whole screen", "Captures the monitor under the mouse right away"),
    ("Snip a window", "Opens the overlay in window mode"),
    ("Snip the last area again", "Captures the same spot as last time, no overlay"),
    ("Copy text from the screen", "Pick an area and copy the text in it"),
    ("Pick a color", "Copies the color under the mouse as hex"),
    ("Open history", "Shows every snip you took"),
    ("Pin the clipboard", "Floats the image on the clipboard above all windows"),
];

pub fn hotkey_get(settings: &Settings, slot: usize) -> Hotkey {
    match slot {
        shortcut::SNIP => settings.key_snip,
        shortcut::FULL_SCREEN => settings.key_full_screen,
        shortcut::WINDOW => settings.key_window,
        shortcut::REPEAT => settings.key_repeat,
        shortcut::TEXT => settings.key_text,
        shortcut::COLOR => settings.key_color,
        shortcut::HISTORY => settings.key_history,
        _ => settings.key_pin_clipboard,
    }
}

pub fn hotkey_set(settings: &mut Settings, slot: usize, hotkey: Hotkey) {
    match slot {
        shortcut::SNIP => settings.key_snip = hotkey,
        shortcut::FULL_SCREEN => settings.key_full_screen = hotkey,
        shortcut::WINDOW => settings.key_window = hotkey,
        shortcut::REPEAT => settings.key_repeat = hotkey,
        shortcut::TEXT => settings.key_text = hotkey,
        shortcut::COLOR => settings.key_color = hotkey,
        shortcut::HISTORY => settings.key_history = hotkey,
        _ => settings.key_pin_clipboard = hotkey,
    }
}

fn percent(value: f32) -> String {
    format!("{}%", (value * 100.0).round())
}

fn seconds(value: f32) -> String {
    format!("{value:.0} s")
}

fn degrees(value: f32) -> String {
    format!("{value:.0}\u{00B0}")
}

fn border_style(settings: &Settings, style: BorderStyle) -> bool {
    settings.border_style == style
}

fn pattern_shape(settings: &Settings, shape: PatternShape) -> bool {
    border_style(settings, BorderStyle::Pattern) && settings.border_pattern == shape
}

fn rows() -> Vec<Row> {
    [
        general_rows(),
        shortcut_rows(),
        snipping_rows(),
        after_a_snip_rows(),
        border_rows(),
        saving_rows(),
        history_rows(),
        appearance_rows(),
        editor_rows(),
        text_recognition_rows(),
        about_rows(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn general_rows() -> Vec<Row> {
    vec![
        row(
            page::GENERAL,
            "Start with Windows",
            "Keeps the shortcuts working from the moment you sign in",
            Control::Toggle(|settings| settings.run_at_startup, |settings, value| settings.run_at_startup = value),
        ),
        row(
            page::GENERAL,
            "Show the tray icon",
            "Snip, history and settings from the notification area",
            Control::Toggle(|settings| settings.tray_icon, |settings, value| settings.tray_icon = value),
        ),
        row(
            page::GENERAL,
            "Shutter sound",
            "A soft click when a snip is taken",
            Control::Toggle(|settings| settings.sound, |settings, value| settings.sound = value),
        ),
        row(
            page::GENERAL,
            "Hide pins from captures",
            "Pinned snips stay out of new snips and screen recordings",
            Control::Toggle(
                |settings| settings.exclude_from_capture,
                |settings, value| settings.exclude_from_capture = value,
            ),
        ),
        row(
            page::GENERAL,
            "Pin opacity",
            "Where new pins start, Ctrl+scroll on a pin changes just that one",
            Control::Slider {
                min: MIN_PIN_OPACITY,
                max: 1.0,
                step: 0.05,
                get: |settings| settings.pin_opacity,
                set: |settings, value| settings.pin_opacity = value,
                format: percent,
            },
        ),
        row(
            page::GENERAL,
            "Pin shadow",
            "A soft shadow under pinned snips",
            Control::Toggle(|settings| settings.pin_shadow, |settings, value| settings.pin_shadow = value),
        ),
    ]
}

fn shortcut_rows() -> Vec<Row> {
    vec![
        row(
            page::SHORTCUTS,
            "Print Screen key",
            "PrtSc opens the snip overlay instead of the Windows one",
            Control::Toggle(|settings| settings.print_screen, |settings, value| settings.print_screen = value),
        ),
        hotkey_row(shortcut::SNIP),
        hotkey_row(shortcut::FULL_SCREEN),
        hotkey_row(shortcut::WINDOW),
        hotkey_row(shortcut::REPEAT),
        hotkey_row(shortcut::TEXT),
        hotkey_row(shortcut::COLOR),
        hotkey_row(shortcut::HISTORY),
        hotkey_row(shortcut::PIN_CLIPBOARD),
    ]
}

fn snipping_rows() -> Vec<Row> {
    vec![
        row(
            page::SNIPPING,
            "Start in",
            "The mode the overlay opens with",
            Control::Choice(
                &["Rectangle", "Freeform", "Window", "Full screen"],
                |settings| SnipMode::ALL.iter().position(|candidate| *candidate == settings.mode).unwrap_or(0),
                |settings, i| settings.mode = SnipMode::ALL[i],
            ),
        ),
        row(
            page::SNIPPING,
            "Remember the last mode",
            "Switching modes in the overlay changes the one above",
            Control::Toggle(|settings| settings.remember_mode, |settings, value| settings.remember_mode = value),
        ),
        row(
            page::SNIPPING,
            "Highlight windows",
            "Hovering shows the window under the mouse; a click snips it",
            Control::Toggle(|settings| settings.detect_windows, |settings, value| settings.detect_windows = value),
        ),
        row(
            page::SNIPPING,
            "Snap to edges",
            "Dragging sticks to window and screen edges",
            Control::Toggle(|settings| settings.snap_edges, |settings, value| settings.snap_edges = value),
        ),
        row(
            page::SNIPPING,
            "Adjust before capturing",
            "Keep the selection open with handles and actions instead of snipping on release",
            Control::Toggle(
                |settings| settings.adjust_before_capture,
                |settings, value| settings.adjust_before_capture = value,
            ),
        ),
        row(
            page::SNIPPING,
            "Full screen snips",
            "What a full screen snip covers",
            Control::Choice(
                &["The monitor under the mouse", "All monitors"],
                |settings| (settings.full_screen_scope == FullScreenScope::AllMonitors) as usize,
                |settings, i| {
                    settings.full_screen_scope =
                        if i == 1 { FullScreenScope::AllMonitors } else { FullScreenScope::CurrentMonitor }
                },
            ),
        ),
        row(
            page::SNIPPING,
            "Window snips",
            "Covered parts of a window can be captured too",
            Control::Choice(
                &["What's on screen", "The window alone"],
                |settings| (settings.window_method == WindowMethod::Content) as usize,
                |settings, i| {
                    settings.window_method = if i == 1 { WindowMethod::Content } else { WindowMethod::Visible }
                },
            ),
        ),
        row(
            page::SNIPPING,
            "Include the mouse pointer",
            "Draws the pointer into the snip",
            Control::Toggle(|settings| settings.include_cursor, |settings, value| settings.include_cursor = value),
        ),
        row(
            page::SNIPPING,
            "Magnifier",
            "A loupe next to the pointer with the color under it (M toggles it)",
            Control::Toggle(|settings| settings.magnifier, |settings, value| settings.magnifier = value),
        ),
        row(
            page::SNIPPING,
            "Magnifier zoom",
            "How big each pixel is in the loupe",
            Control::Slider {
                min: 4.0,
                max: 16.0,
                step: 1.0,
                get: |settings| settings.magnifier_zoom as f32,
                set: |settings, value| settings.magnifier_zoom = value as u32,
                format: |value| format!("{value:.0}x"),
            },
        ),
        row(
            page::SNIPPING,
            "Crosshair",
            "Guide lines through the pointer",
            Control::Toggle(|settings| settings.crosshair, |settings, value| settings.crosshair = value),
        ),
        row(
            page::SNIPPING,
            "Size label",
            "Shows width and height while you drag",
            Control::Toggle(|settings| settings.size_label, |settings, value| settings.size_label = value),
        ),
        row(
            page::SNIPPING,
            "Dim the screen",
            "How dark everything outside the selection gets",
            Control::Slider {
                min: 0.0,
                max: 0.8,
                step: 0.05,
                get: |settings| settings.dim,
                set: |settings, value| settings.dim = value,
                format: percent,
            },
        ),
        row(
            page::SNIPPING,
            "Delay",
            "Wait before snipping, for menus and hover states",
            Control::Choice(
                &["None", "3 seconds", "5 seconds", "10 seconds"],
                |settings| DELAYS.iter().position(|candidate| *candidate == settings.delay).unwrap_or(0),
                |settings, i| settings.delay = DELAYS[i],
            ),
        ),
    ]
}

fn after_a_snip_rows() -> Vec<Row> {
    vec![
        row(
            page::AFTER_A_SNIP,
            "Copy to the clipboard",
            "Every snip lands on the clipboard as an image",
            Control::Toggle(|settings| settings.copy, |settings, value| settings.copy = value),
        ),
        row(
            page::AFTER_A_SNIP,
            "Also copy as a file",
            "Lets you paste the saved file into folders and chats",
            Control::Toggle(|settings| settings.clipboard_file, |settings, value| settings.clipboard_file = value),
        ),
        row(
            page::AFTER_A_SNIP,
            "Show a preview",
            "A card in the corner with the snip and quick actions",
            Control::Toggle(|settings| settings.preview, |settings, value| settings.preview = value),
        ),
        row(
            page::AFTER_A_SNIP,
            "Preview stays for",
            "Hovering it keeps it open",
            Control::Slider {
                min: 2.0,
                max: 30.0,
                step: 1.0,
                get: |settings| settings.preview_seconds,
                set: |settings, value| settings.preview_seconds = value,
                format: seconds,
            },
        ),
        row(
            page::AFTER_A_SNIP,
            "Preview corner",
            "Where the card shows up",
            Control::Choice(
                &["Bottom right", "Bottom left", "Top right", "Top left"],
                |settings| {
                    [Corner::BottomRight, Corner::BottomLeft, Corner::TopRight, Corner::TopLeft]
                        .iter()
                        .position(|candidate| *candidate == settings.preview_corner)
                        .unwrap_or(0)
                },
                |settings, i| {
                    settings.preview_corner =
                        [Corner::BottomRight, Corner::BottomLeft, Corner::TopRight, Corner::TopLeft][i]
                },
            ),
        ),
        row(
            page::AFTER_A_SNIP,
            "Clicking the preview",
            "What a click on its thumbnail does",
            Control::Choice(
                &["Opens the editor", "Opens the saved file", "Pins it to the screen"],
                |settings| match settings.thumbnail_click {
                    ThumbnailClick::Edit => 0,
                    ThumbnailClick::OpenFile => 1,
                    ThumbnailClick::Pin => 2,
                },
                |settings, i| {
                    settings.thumbnail_click = [ThumbnailClick::Edit, ThumbnailClick::OpenFile, ThumbnailClick::Pin][i]
                },
            ),
        ),
        row(
            page::AFTER_A_SNIP,
            "Open the editor right away",
            "Skips the preview and goes straight to markup",
            Control::Toggle(|settings| settings.open_editor, |settings, value| settings.open_editor = value),
        ),
        row(
            page::AFTER_A_SNIP,
            "Scale to 100%",
            "Shrinks snips from scaled screens to their normal size",
            Control::Toggle(|settings| settings.scale_to_100, |settings, value| settings.scale_to_100 = value),
        ),
    ]
}

fn border_rows() -> Vec<Row> {
    let pattern = |settings: &Settings| border_style(settings, BorderStyle::Pattern);
    let gradient = |settings: &Settings| border_style(settings, BorderStyle::Gradient);
    let color =
        || Control::Color(|settings| settings.border_color.clone(), |settings, value| settings.border_color = value);
    let second_color = || {
        Control::Color(
            |settings| settings.border_second_color.clone(),
            |settings, value| settings.border_second_color = value,
        )
    };
    vec![
        row(
            page::BORDER,
            "Add a border",
            "Frames every snip before it's copied and saved",
            Control::Toggle(|settings| settings.border, |settings, value| settings.border = value),
        ),
        row(
            page::BORDER,
            "Style",
            "What fills the border",
            Control::Choice(
                &["Solid color", "Gradient", "Picture", "Pattern"],
                |settings| BorderStyle::ALL.iter().position(|style| *style == settings.border_style).unwrap_or(0),
                |settings, i| settings.border_style = BorderStyle::ALL[i],
            ),
        ),
        row(
            page::BORDER,
            "Width",
            "How far it reaches out from the snip",
            Control::Pixels {
                min: 0,
                max: MAX_BORDER_WIDTH,
                get: |settings| settings.border_width,
                set: |settings, value| settings.border_width = value,
            },
        ),
        row(page::BORDER, "Color", "", color()).when(|settings| border_style(settings, BorderStyle::Solid)),
        row(page::BORDER, "Start color", "", color()).when(gradient),
        row(page::BORDER, "End color", "", second_color()).when(gradient),
        row(
            page::BORDER,
            "Direction",
            "Which way the gradient runs, 0\u{00B0} is left to right",
            Control::Slider {
                min: 0.0,
                max: 360.0,
                step: 15.0,
                get: |settings| settings.border_gradient_angle,
                set: |settings, value| settings.border_gradient_angle = value,
                format: degrees,
            },
        )
        .when(gradient),
        row(page::BORDER, "Picture", "Fills the border, cropped to fit", Control::BorderImage)
            .when(|settings| border_style(settings, BorderStyle::Picture)),
        row(
            page::BORDER,
            "Pattern",
            "What repeats over the background",
            Control::Choice(
                &["Dots", "Squares", "Stripes", "An image, like a logo"],
                |settings| PatternShape::ALL.iter().position(|shape| *shape == settings.border_pattern).unwrap_or(0),
                |settings, i| settings.border_pattern = PatternShape::ALL[i],
            ),
        )
        .when(pattern),
        row(page::BORDER, "Image", "Its see-through parts show the background", Control::BorderImage)
            .when(|settings| pattern_shape(settings, PatternShape::Image)),
        row(page::BORDER, "Background", "", color()).when(pattern),
        row(page::BORDER, "Pattern color", "", second_color()).when(|settings| {
            border_style(settings, BorderStyle::Pattern) && settings.border_pattern != PatternShape::Image
        }),
        row(
            page::BORDER,
            "Size",
            "Each one, the longest side for an image",
            Control::Pixels {
                min: MIN_PATTERN_SIZE,
                max: MAX_PATTERN_SIZE,
                get: |settings| settings.border_pattern_size,
                set: |settings, value| settings.border_pattern_size = value,
            },
        )
        .when(pattern),
        row(
            page::BORDER,
            "Spacing",
            "The gap between them",
            Control::Pixels {
                min: 0,
                max: MAX_PATTERN_SIZE,
                get: |settings| settings.border_pattern_gap,
                set: |settings, value| settings.border_pattern_gap = value,
            },
        )
        .when(pattern),
        row(
            page::BORDER,
            "Tilt",
            "Turns the whole pattern",
            Control::Slider {
                min: -45.0,
                max: 45.0,
                step: 1.0,
                get: |settings| settings.border_pattern_tilt,
                set: |settings, value| settings.border_pattern_tilt = value,
                format: degrees,
            },
        )
        .when(pattern),
        row(
            page::BORDER,
            "Pattern opacity",
            "",
            Control::Slider {
                min: 0.1,
                max: 1.0,
                step: 0.05,
                get: |settings| settings.border_pattern_opacity,
                set: |settings, value| settings.border_pattern_opacity = value,
                format: percent,
            },
        )
        .when(pattern),
        row(
            page::BORDER,
            "Offset every other row",
            "Half a step over, like bricks",
            Control::Toggle(
                |settings| settings.border_pattern_stagger,
                |settings, value| settings.border_pattern_stagger = value,
            ),
        )
        .when(|settings| {
            border_style(settings, BorderStyle::Pattern) && settings.border_pattern != PatternShape::Stripes
        }),
        row(
            page::BORDER,
            "Rounded corners",
            "Rounds the snip, and the border along with it",
            Control::Pixels {
                min: 0,
                max: MAX_BORDER_RADIUS,
                get: |settings| settings.border_radius,
                set: |settings, value| settings.border_radius = value,
            },
        ),
        row(
            page::BORDER,
            "Shadow",
            "Lifts the snip off a wide border",
            Control::Slider {
                min: 0.0,
                max: 1.0,
                step: 0.05,
                get: |settings| settings.border_shadow,
                set: |settings, value| settings.border_shadow = value,
                format: |value| if value <= 0.0 { "Off".into() } else { percent(value) },
            },
        ),
    ]
}

fn saving_rows() -> Vec<Row> {
    vec![
        row(
            page::SAVING,
            "Save every snip",
            "Writes each snip to a file as well",
            Control::Toggle(|settings| settings.auto_save, |settings, value| settings.auto_save = value),
        ),
        row(page::SAVING, "Folder", "Where saved snips go", Control::Folder),
        row(
            page::SAVING,
            "Subfolder per month",
            "Like 2026-12",
            Control::Toggle(|settings| settings.month_folders, |settings, value| settings.month_folders = value),
        ),
        row(
            page::SAVING,
            "File name",
            "{date} {time} {app} {title} {w} {h} {yyyy} {MM} {dd} {HH} {mm} {ss}",
            Control::Text(
                "Snip {date} {time}",
                |settings| settings.file_name.clone(),
                |settings, value| settings.file_name = value,
            ),
        ),
        row(
            page::SAVING,
            "Format",
            "PNG keeps every pixel; JPEG is smaller",
            Control::Choice(
                &["PNG", "JPEG", "BMP", "TIFF"],
                |settings| settings.format as usize,
                |settings, i| {
                    settings.format = [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::Bmp, ImageFormat::Tiff][i]
                },
            ),
        ),
        row(
            page::SAVING,
            "JPEG quality",
            "",
            Control::Slider {
                min: 40.0,
                max: 100.0,
                step: 1.0,
                get: |settings| settings.jpeg_quality as f32,
                set: |settings, value| settings.jpeg_quality = value as u32,
                format: |value| format!("{value:.0}"),
            },
        ),
        row(
            page::SAVING,
            "PNG compression",
            "Smaller files take a little longer",
            Control::Choice(
                &["Fast", "Balanced", "Smallest"],
                |settings| settings.png_level as usize,
                |settings, i| settings.png_level = [PngLevel::Fast, PngLevel::Balanced, PngLevel::Small][i],
            ),
        ),
    ]
}

fn history_rows() -> Vec<Row> {
    vec![
        row(
            page::HISTORY,
            "Keep a history",
            "Every snip is kept so you can find it again",
            Control::Toggle(|settings| settings.history, |settings, value| settings.history = value),
        ),
        row(
            page::HISTORY,
            "Keep at most",
            "Older snips go first",
            Control::Choice(
                &["100 snips", "250 snips", "500 snips", "1000 snips", "2500 snips", "No limit"],
                |settings| {
                    HISTORY_LIMITS.iter().position(|candidate| *candidate == settings.history_limit).unwrap_or(2)
                },
                |settings, i| settings.history_limit = HISTORY_LIMITS[i],
            ),
        ),
        row(
            page::HISTORY,
            "Keep for",
            "",
            Control::Choice(
                &["1 week", "30 days", "60 days", "1 year", "Forever"],
                |settings| HISTORY_DAYS.iter().position(|candidate| *candidate == settings.history_days).unwrap_or(2),
                |settings, i| settings.history_days = HISTORY_DAYS[i],
            ),
        ),
        row(
            page::HISTORY,
            "History folder",
            "Open it, or clear it from the history window",
            Control::Button("Open", ButtonAction::OpenHistoryFolder),
        ),
    ]
}

fn appearance_rows() -> Vec<Row> {
    vec![
        row(
            page::APPEARANCE,
            "Theme",
            "",
            Control::Choice(
                &["Windows setting", "Dark", "Light"],
                |settings| settings.theme as usize,
                |settings, i| settings.theme = [Theme::System, Theme::Dark, Theme::Light][i],
            ),
        ),
        row(page::APPEARANCE, "Accent color", "Windows' accent, or one of your own", Control::Accent),
        row(
            page::APPEARANCE,
            "Glass frost",
            "How much the glass blurs what's behind it",
            Control::Slider {
                min: 0.0,
                max: 1.0,
                step: 0.01,
                get: |settings| settings.glass_frost,
                set: |settings, value| settings.glass_frost = value,
                format: percent,
            },
        ),
        row(
            page::APPEARANCE,
            "Glass tint",
            "How much of the theme color is mixed in",
            Control::Slider {
                min: 0.0,
                max: 1.0,
                step: 0.01,
                get: |settings| settings.glass_tint,
                set: |settings, value| settings.glass_tint = value,
                format: percent,
            },
        ),
        row(
            page::APPEARANCE,
            "Glass refraction",
            "How strongly the edges bend light",
            Control::Slider {
                min: 0.0,
                max: 1.0,
                step: 0.01,
                get: |settings| settings.glass_refraction,
                set: |settings, value| settings.glass_refraction = value,
                format: percent,
            },
        ),
        row(
            page::APPEARANCE,
            "Glass color",
            "Saturation of what shows through",
            Control::Slider {
                min: 0.0,
                max: 1.0,
                step: 0.01,
                get: |settings| settings.glass_saturation,
                set: |settings, value| settings.glass_saturation = value,
                format: percent,
            },
        ),
        row(
            page::APPEARANCE,
            "Live glass",
            "The glass follows what's behind it; off keeps one picture",
            Control::Toggle(|settings| settings.glass_live, |settings, value| settings.glass_live = value),
        ),
        row(
            page::APPEARANCE,
            "Glass refresh",
            "How often live glass looks behind it again",
            Control::Slider {
                min: MIN_GLASS_REFRESH_MILLISECONDS as f32,
                max: 3000.0,
                step: 50.0,
                get: |settings| settings.glass_refresh_milliseconds as f32,
                set: |settings, value| settings.glass_refresh_milliseconds = value as u32,
                format: |value| format!("{value:.0} ms"),
            },
        ),
        row(
            page::APPEARANCE,
            "Reduce transparency",
            "Solid surfaces instead of glass",
            Control::Toggle(
                |settings| settings.reduce_transparency,
                |settings, value| settings.reduce_transparency = value,
            ),
        ),
        row(
            page::APPEARANCE,
            "Animations",
            "Motion everywhere; off makes every change instant",
            Control::Toggle(|settings| settings.animations, |settings, value| settings.animations = value),
        ),
        row(
            page::APPEARANCE,
            "Animation speed",
            "",
            Control::Slider {
                min: 0.5,
                max: 2.0,
                step: 0.05,
                get: |settings| settings.animation_speed,
                set: |settings, value| settings.animation_speed = value,
                format: |value| format!("{value:.2}x"),
            },
        ),
    ]
}

fn editor_rows() -> Vec<Row> {
    vec![
        row(
            page::EDITOR,
            "Default color",
            "The first color the pen and shapes use",
            Control::Color(|settings| settings.editor_color.clone(), |settings, value| settings.editor_color = value),
        ),
        row(
            page::EDITOR,
            "Default stroke",
            "Line width in pixels",
            Control::Slider {
                min: *editor::WIDTH_RANGE.start(),
                max: *editor::WIDTH_RANGE.end(),
                step: editor::WIDTH_STEP,
                get: |settings| settings.editor_width,
                set: |settings, value| settings.editor_width = value,
                format: |value| format!("{value:.0} px"),
            },
        ),
        row(
            page::EDITOR,
            "Text size",
            "For the text tool",
            Control::Slider {
                min: 10.0,
                max: 96.0,
                step: 1.0,
                get: |settings| settings.editor_font_size,
                set: |settings, value| settings.editor_font_size = value,
                format: |value| format!("{value:.0} px"),
            },
        ),
        row(
            page::EDITOR,
            "Close after copying",
            "Copy in the editor also closes it",
            Control::Toggle(
                |settings| settings.editor_close_on_copy,
                |settings, value| settings.editor_close_on_copy = value,
            ),
        ),
        row(page::EDITOR, "External editor", "Open with another app, like Paint or Photoshop", Control::Executable),
    ]
}

fn text_recognition_rows() -> Vec<Row> {
    vec![
        row(page::TEXT_RECOGNITION, "Language", "Which installed language to read", Control::Ocr),
        row(
            page::TEXT_RECOGNITION,
            "Keep line breaks",
            "Off joins everything into one line",
            Control::Toggle(|settings| settings.ocr_line_breaks, |settings, value| settings.ocr_line_breaks = value),
        ),
    ]
}

fn about_rows() -> Vec<Row> {
    vec![
        row(page::ABOUT, "Log", "Every snip and error, one line each", Control::Button("Open", ButtonAction::OpenLog)),
        row(
            page::ABOUT,
            "Settings file",
            "settings.toml, edits are picked up right away",
            Control::Button("Open", ButtonAction::OpenSettingsFile),
        ),
        row(
            page::ABOUT,
            "Reset all settings",
            "Back to how RustSnip started",
            Control::Button("Reset", ButtonAction::Reset),
        ),
        row(
            page::ABOUT,
            "Remove RustSnip",
            "Deletes its history, settings and log, then shows the exe to delete",
            Control::Button("Remove", ButtonAction::RemoveEverything),
        ),
    ]
}

pub struct SettingsWindow {
    pub window: Window,
    pub page: usize,
    query: String,
    pub recording: Option<usize>,
    confirming: Option<ButtonAction>,
    border_preview: Option<BorderPreview>,
}

/// the sample snip with the border as last set
struct BorderPreview {
    settings: Settings,
    dark: bool,
    texture: Texture,
}

/// what the window keeps between frames
struct Kept<'a> {
    recording: &'a mut Option<usize>,
    confirming: &'a mut Option<ButtonAction>,
    border_preview: &'a mut Option<BorderPreview>,
}

impl SettingsWindow {
    pub fn new(context: &Context, placement: RECT) -> Option<SettingsWindow> {
        const MIN_WIDTH: f32 = 640.0;
        const MIN_HEIGHT: f32 = 420.0;
        let options = WindowOptions {
            title: "RustSnip settings".into(),
            style: Style::Frame,
            rect: placement,
            topmost: false,
            min_dips: (MIN_WIDTH, MIN_HEIGHT),
            exclude_from_capture: true,
        };
        let mut window = Window::new(options).ok()?;
        window.frozen_backdrop = !context.settings.glass_live;
        Some(SettingsWindow {
            window,
            page: 0,
            query: String::new(),
            recording: None,
            confirming: None,
            border_preview: None,
        })
    }

    pub fn handle(&mut self, event: &Event) {
        self.window.handle(event);
    }

    /// `index` counts the rows shown on the page
    #[cfg(feature = "preview")]
    pub fn open_color_picker(&mut self, index: usize, title: &str) {
        self.window.ui.popup = Some(sub(sub(id("row"), (self.page, index, title)), "more"));
        self.window.dirty = true;
    }

    pub fn render(&mut self, context: &mut Context) {
        let theme = context.theme.clone();
        if !self.window.moving {
            self.window.refresh_backdrop(false, context.settings.glass_refresh());
        }
        let maximized = self.window.maximized();
        let focused = self.window.input.focused;
        let hwnd = self.window.hwnd;
        let mut chrome_out = None;
        let (page, query) = (&mut self.page, &mut self.query);
        let kept = Kept {
            recording: &mut self.recording,
            confirming: &mut self.confirming,
            border_preview: &mut self.border_preview,
        };
        self.window.frame(&theme, |ui| {
            let chrome = frame::chrome(ui, "Settings", icon::SETTINGS, maximized, focused);
            draw(ui, context, page, query, kept, hwnd);
            chrome_out = Some(chrome);
        });
        if let Some(chrome) = chrome_out {
            if chrome.close {
                context.commands.push(Command::CloseSettings);
            }
            if chrome.minimize {
                self.window.minimize();
            }
            if chrome.maximize {
                self.window.toggle_maximize();
            }
        }
    }
}

fn draw(ui: &mut Ui, context: &mut Context, page: &mut usize, query: &mut String, kept: Kept, hwnd: HWND) {
    let body = frame::body(ui);
    let side = rect(body.x0, body.y0, body.x0 + SIDE_WIDTH, body.y1);
    let sidebar = sidebar(ui, side, page, query);
    let content = rect(side.x1, body.y0, body.x1, body.y1);
    page_rows(ui, context, content, sidebar, (*page, query), kept, hwnd);
}

#[derive(Clone, Copy)]
struct Sidebar {
    search: Rect,
    first: f32,
    searching: bool,
}

fn sidebar(ui: &mut Ui, side: Rect, page: &mut usize, query: &mut String) -> Sidebar {
    const SIDE_INSET: f32 = 8.0;
    const SEARCH_TOP: f32 = 4.0;
    const PAGES_TOP: f32 = 16.0;
    const TAB_GAP: f32 = 4.0;
    const MAX_TAB_RADIUS: f32 = 14.0;
    const BAR_HEIGHT: f32 = 16.0;
    const BAR_X: f32 = 3.0;
    const BAR_WIDTH: f32 = 3.0;
    const BAR_RADIUS: f32 = 1.5;
    const HOVER_FILL: f32 = 0.8;
    const LABEL_INSET: f32 = 8.0;
    let theme = ui.theme;
    let search = rect(
        side.x0 + SIDE_INSET,
        side.y0 + SEARCH_TOP,
        side.x1 - SIDE_INSET,
        side.y0 + SEARCH_TOP + theme::CONTROL_HEIGHT,
    );
    let options = FieldOptions {
        placeholder: "Find a setting",
        glyph: Some(icon::SEARCH),
        clear_button: true,
        ..Default::default()
    };
    widgets::text_field(ui, id("search"), search, query, &options);
    if ui.input.ctrl_key(b'F') {
        ui.take_focus(id("search"));
    }
    let first = search.y1 + PAGES_TOP;
    let step = PAGE_TAB_HEIGHT + TAB_GAP;
    let searching = !query.trim().is_empty();
    let page_slot = |i: usize| rect_at(search.x0, first + i as f32 * step, search.width(), PAGE_TAB_HEIGHT);
    let radius = (PAGE_TAB_HEIGHT * 0.5).min(MAX_TAB_RADIUS);
    let selected = (!searching).then(|| (*page as u64, page_slot(*page)));
    if let Some((lens, opacity)) = ui.lens(id("page-lens"), selected, radius, &theme.pane) {
        let bar_height = BAR_HEIGHT * (lens.height() / PAGE_TAB_HEIGHT).min(1.0);
        ui.painter.shape(
            Rect::centered(point(lens.x0 + BAR_X, lens.center().y), BAR_WIDTH, bar_height),
            BAR_RADIUS,
            theme.accent,
            None,
            None,
            opacity,
        );
    }
    let glyph_x = side.x0 + theme::EDGE + widgets::GLYPH * 0.5;
    let label_x = side.x0 + theme::EDGE + theme::LABEL_X;
    for (i, (name, glyph)) in PAGES.iter().enumerate() {
        let slot = page_slot(i);
        let response = ui.interact(sub(id("page"), i), slot);
        let hover = ui.hover_amount(&response);
        let on = i == *page && !searching;
        if !on {
            ui.painter.shape(slot, radius, theme.fill_hover.alpha(hover * HOVER_FILL), None, None, 1.0);
        }
        let color = if on { theme.text } else { theme.text2.lerp(theme.text, hover) };
        ui.painter.icon(*glyph, point(glyph_x, slot.center().y), widgets::GLYPH, color);
        ui.painter.text(name, rect(label_x, slot.y0, slot.x1 - LABEL_INSET, slot.y1), &theme::BODY, color);
        if response.clicked {
            *page = i;
            query.clear();
            widgets::scroll_to(ui, id("rows"), 0.0);
        }
    }
    Sidebar { search, first, searching }
}

fn page_rows(
    ui: &mut Ui,
    context: &mut Context,
    content: Rect,
    sidebar: Sidebar,
    (page, query): (usize, &str),
    kept: Kept,
    hwnd: HWND,
) {
    const LEFT: f32 = 12.0;
    const GROUP_GAP: f32 = 12.0;
    const HEADING_GAP: f32 = 8.0;
    const ROW_GAP: f32 = 4.0;
    const BOTTOM: f32 = 20.0;
    const EMPTY_BOTTOM: f32 = 24.0;
    let theme = ui.theme;
    let Sidebar { search, first, searching } = sidebar;
    let Kept { recording, confirming, border_preview } = kept;
    ui.push_clip(content);
    let well = rect(content.x0, content.y0, content.x1 + theme::WINDOW_RADIUS, content.y1 + theme::WINDOW_RADIUS);
    ui.painter.shape(well, theme::WINDOW_RADIUS, theme.content_wash, None, None, 1.0);
    ui.pop_clip();
    let all: Vec<Row> =
        rows().into_iter().filter(|candidate| candidate.shown.is_none_or(|shown| shown(&context.settings))).collect();
    let needle = query.trim().to_lowercase();
    let shown: Vec<&Row> = if searching {
        all.iter()
            .filter(|candidate| {
                candidate.title.to_lowercase().contains(&needle)
                    || candidate.description.to_lowercase().contains(&needle)
                    || PAGES[candidate.page].0.to_lowercase().contains(&needle)
            })
            .collect()
    } else {
        all.iter().filter(|candidate| candidate.page == page).collect()
    };
    let title =
        if searching { format!("Results for \u{201C}{}\u{201D}", query.trim()) } else { PAGES[page].0.to_string() };
    let before = context.settings.clone();
    let search_offset = search.y0 - content.y0;
    let first_offset = first - content.y0;
    widgets::scroll_area(ui, id("rows"), content, |ui, y0| {
        let x0 = content.x0 + LEFT;
        let width = (content.x1 - theme::EDGE - x0).min(MAX_WIDTH);
        ui.painter.text(
            &title,
            rect_at(x0, y0 + search_offset, width, theme::CONTROL_HEIGHT),
            &theme::TITLE,
            theme.text,
        );
        let mut y = y0 + first_offset;
        if shown.is_empty() {
            ui.painter.text(
                "No setting matches that.",
                rect_at(x0, y, width, theme::BODY_LINE),
                &theme::BODY,
                theme.text2,
            );
            return y - y0 + theme::BODY_LINE + EMPTY_BOTTOM;
        }
        if !searching && page == page::ABOUT {
            y = about(ui, rect_at(x0, y, width, 0.0), context) + GROUP_GAP;
        }
        if !searching && page == page::BORDER {
            y = border_preview_card(ui, rect_at(x0, y, width, 0.0), &context.settings, border_preview) + GROUP_GAP;
        }
        let mut last_page = usize::MAX;
        for (i, setting) in shown.iter().enumerate() {
            if searching && setting.page != last_page {
                if last_page != usize::MAX {
                    y += GROUP_GAP;
                }
                ui.painter.text(
                    PAGES[setting.page].0,
                    rect_at(x0, y, width, theme::BODY_LINE),
                    &theme::BODY_STRONG,
                    theme.text,
                );
                y += theme::BODY_LINE + HEADING_GAP;
                last_page = setting.page;
            }
            let area = rect_at(x0, y, width, ROW_HEIGHT);
            if area.y1 > ui.clip().y0 - 100.0 && area.y0 < ui.clip().y1 + 100.0 {
                row_ui(ui, context, setting, area, i, recording, confirming, hwnd);
            }
            y += ROW_HEIGHT + ROW_GAP;
        }
        y - y0 + BOTTOM
    });
    if before != context.settings {
        context.settings_changed = true;
    }
}

fn about(ui: &mut Ui, area: Rect, context: &Context) -> f32 {
    const CARD_HEIGHT: f32 = 96.0;
    const TILE: f32 = 64.0;
    const TILE_RADIUS: f32 = 16.0;
    const GLYPH: f32 = 32.0;
    const SHADOW_OPACITY: f32 = 0.3;
    const SHADOW_OFFSET: f32 = 3.0;
    const SHADOW_SOFTNESS: f32 = 10.0;
    let theme = ui.theme;
    let card = rect_at(area.x0, area.y0, area.width(), CARD_HEIGHT);
    widgets::card(ui, card);
    let icon_area = rect_at(card.x0 + ROW_PADDING, card.center().y - TILE * 0.5, TILE, TILE);
    ui.painter.shape(
        icon_area,
        TILE_RADIUS,
        theme.accent,
        None,
        Some(crate::graphics::painter::Shadow::new(SHADOW_OPACITY, SHADOW_OFFSET, SHADOW_SOFTNESS)),
        1.0,
    );
    ui.painter.icon(icon::CLIPPING, icon_area.center(), GLYPH, theme.accent_text);
    let x = icon_area.x1 + ROW_PADDING;
    let width = card.x1 - ROW_PADDING - x;
    let top = card.center().y - (theme::SUBTITLE_LINE + theme::BODY_LINE) * 0.5;
    ui.painter.text("RustSnip", rect_at(x, top, width, theme::SUBTITLE_LINE), &theme::SUBTITLE, theme.text);
    let version = format!(
        "Version {}{}{} snips in history",
        env!("CARGO_PKG_VERSION"),
        theme::DOT,
        context.history.entries.len()
    );
    ui.painter.text(
        &version,
        rect_at(x, top + theme::SUBTITLE_LINE, width, theme::BODY_LINE),
        &theme::BODY,
        theme.text2,
    );
    card.y1
}

fn border_preview_card(
    ui: &mut Ui,
    area: Rect,
    settings: &Settings,
    border_preview: &mut Option<BorderPreview>,
) -> f32 {
    const CARD_HEIGHT: f32 = 300.0;
    const INSET: f32 = 20.0;
    const OFF_OPACITY: f32 = 0.35;
    let card = rect_at(area.x0, area.y0, area.width(), CARD_HEIGHT);
    widgets::card(ui, card);
    let dark = ui.theme.dark;
    if border_preview.as_ref().is_none_or(|shown| shown.dark != dark || shown.settings != *settings) {
        let framed = crate::border::apply(&sample_snip(dark), settings);
        let stride = framed.width * BYTES_PER_PIXEL as u32;
        *border_preview = Texture::from_pixels(&graphics(), framed.width, framed.height, &framed.pixels, stride, true)
            .ok()
            .map(|texture| BorderPreview { settings: settings.clone(), dark, texture });
    }
    if let Some(shown) = border_preview.as_ref() {
        let (width, height) = (shown.texture.width as f32, shown.texture.height as f32);
        let room = card.shrink(INSET);
        let fit = (room.width() / width).min(room.height() / height);
        let options = ImageOptions { opacity: if settings.border { 1.0 } else { OFF_OPACITY }, ..Default::default() };
        ui.painter.image(
            &shown.texture,
            Rect::centered(room.center(), width * fit, height * fit),
            rect(0.0, 0.0, width, height),
            &options,
        );
    }
    card.y1
}

#[derive(Clone, Copy)]
enum Shade {
    Window,
    TitleBar,
    Sidebar,
    Heading,
    Line,
    Accent,
}

/// a made-up app window, x, y, width, height
const SAMPLE_BLOCKS: [(u32, u32, u32, u32, Shade); 18] = [
    (0, 0, 640, 400, Shade::Window),
    (0, 0, 640, 36, Shade::TitleBar),
    (0, 36, 150, 364, Shade::Sidebar),
    (20, 64, 96, 8, Shade::Line),
    (20, 96, 72, 8, Shade::Line),
    (20, 128, 110, 8, Shade::Line),
    (20, 160, 84, 8, Shade::Line),
    (20, 192, 64, 8, Shade::Line),
    (180, 64, 220, 16, Shade::Heading),
    (180, 104, 420, 8, Shade::Line),
    (180, 126, 380, 8, Shade::Line),
    (180, 148, 410, 8, Shade::Line),
    (180, 170, 300, 8, Shade::Line),
    (180, 210, 400, 8, Shade::Line),
    (180, 232, 360, 8, Shade::Line),
    (180, 254, 240, 8, Shade::Line),
    (180, 300, 120, 32, Shade::Accent),
    (316, 300, 96, 32, Shade::Sidebar),
];
const SAMPLE_WIDTH: u32 = 640;
const SAMPLE_HEIGHT: u32 = 400;

fn sample_snip(dark: bool) -> Image {
    const ACCENT: u32 = 0xFF8C00;
    let shade = |shade: Shade| match (shade, dark) {
        (Shade::Window, false) => 0xFFFFFF,
        (Shade::Window, true) => 0x202020,
        (Shade::TitleBar, false) => 0xEDEDED,
        (Shade::TitleBar, true) => 0x2C2C2C,
        (Shade::Sidebar, false) => 0xF5F5F5,
        (Shade::Sidebar, true) => 0x272727,
        (Shade::Heading, false) => 0x1F1F1F,
        (Shade::Heading, true) => 0xE8E8E8,
        (Shade::Line, false) => 0xD4D4D4,
        (Shade::Line, true) => 0x4A4A4A,
        (Shade::Accent, _) => ACCENT,
    };
    let mut image = Image::new(SAMPLE_WIDTH, SAMPLE_HEIGHT);
    for (x, y, width, height, which) in SAMPLE_BLOCKS {
        let mut bgra = u32::to_le_bytes(shade(which));
        bgra[ALPHA] = u8::MAX;
        for row in y..y + height {
            let start = (row * SAMPLE_WIDTH + x) as usize * BYTES_PER_PIXEL;
            let span = &mut image.pixels[start..start + width as usize * BYTES_PER_PIXEL];
            span.as_chunks_mut::<BYTES_PER_PIXEL>().0.fill(bgra);
        }
    }
    image
}

#[allow(clippy::too_many_arguments)]
fn row_ui(
    ui: &mut Ui,
    context: &mut Context,
    setting: &Row,
    area: Rect,
    index: usize,
    recording: &mut Option<usize>,
    confirming: &mut Option<ButtonAction>,
    hwnd: HWND,
) {
    let theme = ui.theme;
    widgets::card(ui, area);
    let row_id = sub(id("row"), (setting.page, index, setting.title));
    let control_width = match setting.control {
        Control::Toggle(..) => TOGGLE_WIDTH,
        Control::Color(..) => COLOR_WIDTH,
        Control::Accent => COLOR_WIDTH + SWATCH,
        Control::Button(..) => BUTTON_WIDTH,
        _ => FIELD_WIDTH,
    };
    let control_area = rect(area.x1 - ROW_PADDING - control_width, area.y0, area.x1 - ROW_PADDING, area.y1);
    row_text(ui, setting, area, control_area);
    let center_y = area.center().y;
    let half = theme::CONTROL_HEIGHT * 0.5;
    let field_area = rect(control_area.x0, center_y - half, control_area.x1, center_y + half);
    let place = ControlPlace { id: row_id, column: control_area, field: field_area, center_y };
    let settings = &mut context.settings;
    match &setting.control {
        Control::Toggle(get, set) => {
            let mut value = get(settings);
            let label = if value { "On" } else { "Off" };
            ui.painter.text(
                label,
                rect(
                    control_area.x0 - STATE_GAP - STATE_WIDTH,
                    control_area.y0,
                    control_area.x0 - STATE_GAP,
                    control_area.y1,
                ),
                &theme::BODY.right(),
                theme.text2,
            );
            if widgets::toggle(ui, row_id, field_area, &mut value) {
                set(settings, value);
            }
        }
        Control::Choice(options, get, set) => {
            let mut value = get(settings);
            if widgets::dropdown(ui, row_id, field_area, options, &mut value) {
                set(settings, value);
            }
        }
        Control::Slider { min, max, step, get, set, format } => {
            let mut value = get(settings);
            let label = format(value);
            if widgets::slider_labeled(ui, row_id, field_area, &mut value, *min..=*max, *step, &label) {
                set(settings, value);
            }
        }
        Control::Pixels { min, max, get, set } => {
            // squared, so small sizes get most of the track
            let pixels = get(settings);
            let range = (max - min) as f32;
            let mut position = (pixels.saturating_sub(*min) as f32 / range).sqrt();
            let label = format!("{pixels} px");
            if widgets::slider_labeled(ui, row_id, field_area, &mut position, 0.0..=1.0, 0.0, &label) {
                set(settings, min + (position * position * range).round() as u32);
            }
        }
        Control::Text(placeholder, get, set) => {
            let mut value = get(settings);
            let options = FieldOptions { placeholder, ..Default::default() };
            if widgets::text_field(ui, row_id, field_area, &mut value, &options).changed {
                set(settings, value);
            }
        }
        Control::Folder => {
            let start = settings.save_folder();
            let shown = start.display().to_string();
            let pick = |_: &str| crate::export::folder_dialog(hwnd, &start);
            path_field(ui, place, &mut settings.save_directory, &shown, (icon::FOLDER, "Choose a folder"), pick);
        }
        Control::Executable => {
            let pick = |_: &str| crate::export::executable_dialog(hwnd);
            path_field(ui, place, &mut settings.external_editor, "mspaint", (icon::OPEN_WITH, "Choose an app"), pick);
        }
        Control::BorderImage => {
            let pick = |current: &str| crate::export::image_dialog(hwnd, Path::new(current));
            path_field(ui, place, &mut settings.border_image, "No image yet", (icon::PICTURE, "Choose an image"), pick);
        }
        Control::Hotkey(slot) => hotkey_field(ui, place, *slot, settings, &mut context.commands, recording),
        Control::Color(get, set) => {
            let current = get(settings);
            if let Some(picked) = color_row(ui, row_id, control_area, center_y, &current, &mut context.commands) {
                set(settings, picked);
            }
        }
        Control::Accent => accent_picker(ui, place, settings, &mut context.commands),
        Control::Ocr => ocr_language(ui, place, settings, &context.ocr_languages),
        Control::Button(label, action) => action_button(ui, place, label, *action, context, confirming),
    }
}

#[derive(Clone, Copy)]
struct ControlPlace {
    id: Id,
    column: Rect,
    field: Rect,
    center_y: f32,
}

fn row_text(ui: &mut Ui, setting: &Row, area: Rect, control_area: Rect) {
    const TEXT_GAP: f32 = 16.0;
    let theme = ui.theme;
    let text_end = if matches!(setting.control, Control::Toggle(..)) {
        control_area.x0 - STATE_GAP - STATE_WIDTH
    } else {
        control_area.x0
    } - TEXT_GAP;
    let text_area = rect(area.x0 + ROW_PADDING, area.y0, text_end, area.y1);
    if setting.description.is_empty() {
        ui.painter.text(setting.title, text_area, &theme::BODY, theme.text);
    } else {
        let top = area.center().y - (theme::BODY_LINE + theme::CAPTION_LINE) * 0.5;
        ui.painter.text(
            setting.title,
            rect_at(text_area.x0, top, text_area.width(), theme::BODY_LINE),
            &theme::BODY,
            theme.text,
        );
        ui.painter.text(
            setting.description,
            rect_at(text_area.x0, top + theme::BODY_LINE, text_area.width(), theme::CAPTION_LINE),
            &theme::CAPTION,
            theme.text2,
        );
    }
}

fn path_field(
    ui: &mut Ui,
    place: ControlPlace,
    value: &mut String,
    placeholder: &str,
    (glyph, tooltip): (char, &str),
    pick: impl FnOnce(&str) -> Option<PathBuf>,
) {
    let ControlPlace { id: row_id, field: field_area, .. } = place;
    let (field, browse) = field_and_button(field_area);
    widgets::text_field(ui, row_id, field, value, &FieldOptions { placeholder, ..Default::default() });
    let response = widgets::button(ui, sub(row_id, "browse"), browse, "", Some(glyph), Kind::Standard);
    ui.tooltip(&response, tooltip);
    if response.clicked {
        if let Some(path) = pick(value) {
            *value = path.display().to_string();
        }
    }
}

fn hotkey_field(
    ui: &mut Ui,
    place: ControlPlace,
    slot: usize,
    settings: &mut Settings,
    commands: &mut Vec<Command>,
    recording: &mut Option<usize>,
) {
    // radians per second
    const PULSE_SPEED: f32 = 5.0;
    const RECORDING_ALPHA: f32 = 0.6;
    const PULSE_ALPHA: f32 = 0.4;
    const TEXT_INSET: f32 = 12.0;
    const CAPS_INSET: f32 = 4.0;
    const CLEAR_INSET: f32 = 4.0;
    const CLEAR_WIDTH: f32 = 28.0;
    let theme = ui.theme;
    let ControlPlace { id: row_id, field, center_y, .. } = place;
    let hotkey = hotkey_get(settings, slot);
    let is_recording = *recording == Some(slot);
    let response = ui.interact(row_id, field);
    let hover = ui.hover_amount(&response);
    let pulse = if is_recording { 0.5 + 0.5 * (crate::app::uptime() * PULSE_SPEED).sin() } else { 0.0 };
    let border = if is_recording {
        (2.0, theme.accent.alpha(RECORDING_ALPHA + PULSE_ALPHA * pulse))
    } else {
        (1.0, theme.stroke)
    };
    ui.painter.shape(field, theme::CONTROL_RADIUS, theme.fill.lerp(theme.fill_hover, hover), Some(border), None, 1.0);
    let text_area = rect(field.x0 + TEXT_INSET, field.y0, field.x1 - TEXT_INSET, field.y1);
    if is_recording {
        ui.painter.text("Press a shortcut, Esc to cancel", text_area, &theme::BODY, theme.accent);
        ui.animate();
    } else if hotkey.is_set() {
        widgets::keycaps(ui, &hotkey.parts(), field.x0 + CAPS_INSET, center_y, theme.text);
    } else {
        ui.painter.text("Not set", text_area, &theme::BODY, theme.text3);
    }
    if response.clicked {
        *recording = if is_recording { None } else { Some(slot) };
        commands.push(Command::RecordHotkey(*recording));
    }
    // drawn after the field to get the click
    let clear = rect(
        field.x1 - CLEAR_INSET - CLEAR_WIDTH,
        field.y0 + CLEAR_INSET,
        field.x1 - CLEAR_INSET,
        field.y1 - CLEAR_INSET,
    );
    if hotkey.is_set()
        && !is_recording
        && widgets::icon_button(ui, sub(row_id, "clear"), clear, icon::CLOSE, "Remove this shortcut").clicked
    {
        hotkey_set(settings, slot, Hotkey::NONE);
    }
}

fn accent_picker(ui: &mut Ui, place: ControlPlace, settings: &mut Settings, commands: &mut Vec<Command>) {
    const GLYPH: f32 = 10.0;
    const GLYPH_ALPHA: f32 = 0.9;
    let theme = ui.theme;
    let ControlPlace { id: row_id, column: control_area, center_y, .. } = place;
    let current = settings.accent.clone();
    let system = crate::ui::theme::system_accent();
    let system_swatch = Rect::centered(point(control_area.x0 + SWATCH * 0.5, center_y), SWATCH_HIT, SWATCH_HIT);
    let response = ui.interact(sub(row_id, "system"), system_swatch);
    let on = current.is_empty();
    let shown = Rect::centered(system_swatch.center(), SWATCH_DOT, SWATCH_DOT);
    ui.painter.shape(
        shown,
        SWATCH_DOT_RADIUS,
        system,
        Some((if on { 2.0 } else { 1.0 }, if on { theme.text } else { theme.stroke })),
        None,
        1.0,
    );
    ui.painter.icon(icon::REFRESH, system_swatch.center(), GLYPH, Color::WHITE.alpha(GLYPH_ALPHA));
    ui.tooltip(&response, "Use the Windows accent");
    if response.clicked {
        settings.accent.clear();
    }
    let rest = rect(control_area.x0 + SWATCH, control_area.y0, control_area.x1, control_area.y1);
    if let Some(picked) = color_row(ui, row_id, rest, center_y, if on { "" } else { &current }, commands) {
        settings.accent = picked;
    }
}

fn ocr_language(ui: &mut Ui, place: ControlPlace, settings: &mut Settings, languages: &[(String, String)]) {
    let ControlPlace { id: row_id, field: field_area, .. } = place;
    let mut names: Vec<String> = vec!["Windows display language".to_string()];
    names.extend(languages.iter().map(|(_, name)| name.clone()));
    let refs: Vec<&str> = names.iter().map(|name| name.as_str()).collect();
    let mut selected = if settings.ocr_language.is_empty() {
        0
    } else {
        languages.iter().position(|(tag, _)| *tag == settings.ocr_language).map_or(0, |i| i + 1)
    };
    if widgets::dropdown(ui, row_id, field_area, &refs, &mut selected) {
        settings.ocr_language = if selected == 0 { String::new() } else { languages[selected - 1].0.clone() };
    }
}

fn action_button(
    ui: &mut Ui,
    place: ControlPlace,
    label: &str,
    action: ButtonAction,
    context: &mut Context,
    confirming: &mut Option<ButtonAction>,
) {
    let ControlPlace { id: row_id, field: field_area, .. } = place;
    let danger = matches!(action, ButtonAction::Reset | ButtonAction::RemoveEverything);
    let armed = *confirming == Some(action);
    let text = if armed { "Sure?" } else { label };
    let kind = if danger { Kind::Danger } else { Kind::Standard };
    if !widgets::button(ui, row_id, field_area, text, None, kind).clicked {
        return;
    }
    if danger && !armed {
        *confirming = Some(action);
        return;
    }
    *confirming = None;
    match action {
        ButtonAction::OpenHistoryFolder => context.commands.push(Command::OpenFile(context.history.folder.clone())),
        ButtonAction::OpenLog => context.commands.push(Command::OpenFile(log_path())),
        ButtonAction::OpenSettingsFile => context.commands.push(Command::OpenFile(crate::settings::path())),
        ButtonAction::Reset => context.settings = Settings::default(),
        ButtonAction::RemoveEverything => context.commands.push(Command::RemoveEverything),
    }
}

const TOGGLE_WIDTH: f32 = 40.0;
const STATE_WIDTH: f32 = 40.0;
const SWATCHES: [u32; 6] = [0xFF4D4D, 0xFF9F1C, 0xFFD60A, 0x34C759, 0x0A84FF, 0x5E5CE6];

fn field_and_button(area: Rect) -> (Rect, Rect) {
    const GAP: f32 = 8.0;
    let button = rect(area.x1 - area.height(), area.y0, area.x1, area.y1);
    (rect(area.x0, area.y0, button.x0 - GAP, area.y1), button)
}

fn color_row(
    ui: &mut Ui,
    row_id: u64,
    area: Rect,
    center_y: f32,
    current: &str,
    commands: &mut Vec<Command>,
) -> Option<String> {
    const HOVER_GROW: f32 = 0.12;
    const RING_WIDTH: f32 = 2.0;
    let theme = ui.theme;
    let more = sub(row_id, "more");
    let mut out = match color_picker::take(more) {
        Some(Picked::Color(color)) => Some(color.to_hex()),
        Some(Picked::FromScreen) => {
            commands.push(Command::PickColorFromScreen(more));
            None
        }
        None => None,
    };
    let current = out.clone().unwrap_or_else(|| current.to_string());
    let current_color = Color::from_hex(&current);
    let field = rect(
        area.x1 - HEX_WIDTH,
        center_y - theme::CONTROL_HEIGHT * 0.5,
        area.x1,
        center_y + theme::CONTROL_HEIGHT * 0.5,
    );
    let mut x = field.x0 - SWATCHES_GAP - (SWATCHES.len() + 1) as f32 * SWATCH;
    let mut on_a_swatch = false;
    for (i, code) in SWATCHES.iter().enumerate() {
        let color = hex(*code);
        let slot = Rect::centered(point(x + SWATCH * 0.5, center_y), SWATCH_HIT, SWATCH_HIT);
        let response = ui.interact(sub(row_id, ("swatch", i)), slot);
        let hover = ui.hover_amount(&response);
        let on = current_color.is_some_and(|parsed| parsed.to_hex() == color.to_hex());
        on_a_swatch |= on;
        let grow = 1.0 + HOVER_GROW * hover;
        let shown = Rect::centered(slot.center(), SWATCH_DOT * grow, SWATCH_DOT * grow);
        ui.painter.shape(
            shown,
            SWATCH_DOT_RADIUS * grow,
            color,
            Some((if on { RING_WIDTH } else { 1.0 }, if on { theme.text } else { theme.stroke })),
            None,
            1.0,
        );
        if response.clicked {
            out = Some(color.to_hex());
        }
        x += SWATCH;
    }
    let slot = Rect::centered(point(x + SWATCH * 0.5, center_y), SWATCH_HIT, SWATCH_HIT);
    let ring =
        (current_color.is_some() && !on_a_swatch).then_some(Ring { gap: 0.0, width: RING_WIDTH, color: theme.text });
    color_picker::more_colors(ui, more, slot, SWATCH_DOT, ring, current_color.unwrap_or(theme.accent));
    // half typed values
    thread_local! {
        static TYPING: std::cell::RefCell<std::collections::HashMap<u64, String>> = Default::default();
    }
    let field_id = sub(row_id, "hex");
    let mut text = if ui.has_focus(field_id) {
        TYPING.with(|typing| typing.borrow().get(&field_id).cloned()).unwrap_or_else(|| current.to_string())
    } else {
        current.to_string()
    };
    let options =
        FieldOptions { placeholder: "#RRGGBB", style: theme::MONOSPACE.weight(weight::REGULAR), ..Default::default() };
    let response = widgets::text_field(ui, field_id, field, &mut text, &options);
    TYPING.with(|typing| typing.borrow_mut().insert(field_id, text.clone()));
    if response.changed {
        if let Some(parsed) = Color::from_hex(&text) {
            out = Some(parsed.to_hex());
        } else if text.is_empty() {
            out = Some(String::new());
        }
    }
    out
}
