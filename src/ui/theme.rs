use crate::geometry::*;
use crate::graphics::painter::{GlassStyle, LensLook, Shadow};
use crate::graphics::text::{weight, Font, TextStyle};
use crate::settings::{self, Settings};
use crate::system::read_dword;
use windows::Win32::System::Registry::HKEY_CURRENT_USER;

// the fluent type ramp
pub const CAPTION: TextStyle = TextStyle::new(12.0);
pub const CAPTION_LINE: f32 = 16.0;
pub const BODY: TextStyle = TextStyle::new(14.0);
pub const BODY_STRONG: TextStyle = TextStyle::new(14.0).weight(weight::SEMIBOLD);
pub const BODY_LINE: f32 = 20.0;
pub const SUBTITLE: TextStyle = TextStyle::new(20.0).weight(weight::SEMIBOLD).font(Font::Display);
pub const SUBTITLE_LINE: f32 = 28.0;
pub const TITLE: TextStyle = TextStyle::new(28.0).weight(weight::SEMIBOLD).font(Font::Display);
pub const MONOSPACE: TextStyle = TextStyle::new(12.0).font(Font::Mono);

/// windows 11 corner radius
pub const WINDOW_RADIUS: f32 = 8.0;
pub const CONTROL_RADIUS: f32 = 6.0;

pub const EDGE: f32 = 20.0;
pub const CONTROL_HEIGHT: f32 = 32.0;
pub const LABEL_X: f32 = 28.0;
pub const DOT: &str = "  \u{00B7}  ";

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub fill: Color,
    pub fill_hover: Color,
    pub fill_press: Color,
    pub stroke: Color,
    pub divider: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub danger: Color,
    pub success: Color,
    pub solid: Color,
    pub pane: GlassStyle,
    pub bar: GlassStyle,
    pub popup: GlassStyle,
    pub content_wash: Color,
    pub speed: f32,
}

pub fn system_is_dark() -> bool {
    let personalize = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    read_dword(HKEY_CURRENT_USER, personalize, "AppsUseLightTheme").is_none_or(|value| value == 0)
}

pub fn system_accent() -> Color {
    // stored as abgr
    const GREEN_SHIFT: u32 = 8;
    const BLUE_SHIFT: u32 = 16;
    match read_dword(HKEY_CURRENT_USER, r"Software\Microsoft\Windows\DWM", "AccentColor") {
        Some(value) => rgb8(value as u8, (value >> GREEN_SHIFT) as u8, (value >> BLUE_SHIFT) as u8),
        None => hex(0x4CC2FF),
    }
}

/// lighter on dark surfaces, darker on light
fn surface_accent(base: Color, dark: bool) -> Color {
    const DARK_LIFT: f32 = 0.38;
    const STILL_DARK: f32 = 0.45;
    const SECOND_LIFT: f32 = 0.25;
    const LIGHT_DROP: f32 = 0.12;
    if dark {
        let lifted = base.lerp(Color::WHITE, DARK_LIFT);
        if lifted.luma() < STILL_DARK {
            lifted.lerp(Color::WHITE, SECOND_LIFT)
        } else {
            lifted
        }
    } else {
        base.lerp(Color::BLACK, LIGHT_DROP)
    }
}

fn accent_text(accent: Color) -> Color {
    const LIGHT_ACCENT: f32 = 0.55;
    const DARK_TEXT_ALPHA: f32 = 0.92;
    if accent.luma() > LIGHT_ACCENT {
        rgba(0.0, 0.0, 0.0, DARK_TEXT_ALPHA)
    } else {
        Color::WHITE
    }
}

impl Theme {
    pub fn new(settings: &Settings) -> Theme {
        let dark = match settings.theme {
            settings::Theme::Dark => true,
            settings::Theme::Light => false,
            settings::Theme::System => system_is_dark(),
        };
        let base_accent = Color::from_hex(&settings.accent).unwrap_or_else(system_accent);
        let accent = surface_accent(base_accent, dark);
        let accent_text = accent_text(accent);
        let ink = if dark { Color::WHITE } else { Color::BLACK };

        let pane = GlassStyle {
            wash: if dark { hex(0x202020).with_alpha(0.18) } else { hex(0xF3F3F3).with_alpha(0.2) },
            ..regular(dark, settings)
        };
        let popup = GlassStyle {
            wash: if dark { Color::BLACK.with_alpha(0.28) } else { Color::WHITE.with_alpha(0.45) },
            shadow: Some(Shadow::new(0.26, 4.0, 22.0)),
            solid: if dark { hex(0x2C2C2C) } else { hex(0xF9F9F9) },
            ..pane
        };

        Theme {
            dark,
            text: ink.alpha(if dark { 0.94 } else { 0.9 }),
            text2: ink.alpha(if dark { 0.7 } else { 0.62 }),
            text3: ink.alpha(if dark { 0.46 } else { 0.45 }),
            fill: ink.alpha(if dark { 0.065 } else { 0.05 }),
            fill_hover: ink.alpha(if dark { 0.105 } else { 0.08 }),
            fill_press: ink.alpha(if dark { 0.045 } else { 0.035 }),
            stroke: ink.alpha(if dark { 0.1 } else { 0.09 }),
            divider: ink.alpha(if dark { 0.08 } else { 0.07 }),
            accent,
            accent_text,
            danger: if dark { hex(0xFF7A7A) } else { hex(0xC42B1C) },
            success: if dark { hex(0x6CCB5F) } else { hex(0x0F7B0F) },
            solid: if dark { hex(0x202024) } else { hex(0xF6F6F8) },
            pane,
            bar: popup,
            popup,
            content_wash: match (dark, settings.reduce_transparency) {
                (true, false) => hex(0x141414).with_alpha(0.22),
                (true, true) => hex(0x141414).with_alpha(0.45),
                (false, false) => Color::WHITE.with_alpha(0.35),
                (false, true) => Color::WHITE.with_alpha(0.5),
            },
            speed: if settings.animations { settings.animation_speed } else { 0.0 },
        }
    }
}

/// maps our 0..1 onto rustyfiles 0..100
fn piece(value: f32, low: f32, middle: f32, high: f32) -> f32 {
    let value = clamp01(value);
    if value <= 0.5 {
        lerp(low, middle, value / 0.5)
    } else {
        lerp(middle, high, (value - 0.5) / 0.5)
    }
}

fn regular(dark: bool, settings: &Settings) -> GlassStyle {
    let tint =
        if dark { piece(settings.glass_tint, 0.0, 0.10, 0.20) } else { piece(settings.glass_tint, 0.0, 0.70, 0.92) };
    let lens = LensLook {
        frost: 4.0,
        rim_max: 10.0,
        rim_fraction: 0.45,
        depth: 0.9,
        zoom: 1.04,
        brightness: 1.08,
        tint: Color::WHITE.with_alpha(if dark { 0.10 } else { tint + (1.0 - tint) * 0.4 }),
        highlight: 0.6,
        dark_line: 0.2,
        shadow: 0.22,
        shadow_offset: 1.5,
        shadow_blur: 8.0,
        fill: Color::WHITE.with_alpha(if dark { 0.085 } else { 0.55 }),
        border: Color::WHITE.with_alpha(if dark { 0.2 } else { 0.6 }),
    };
    GlassStyle {
        depth: piece(settings.glass_refraction, 0.0, 1.6, 2.4),
        bezel: 0.421,
        max_bezel: 44.0,
        zoom: 1.0,
        dispersion: 0.0,
        blur: piece(settings.glass_frost, 0.0, 10.351, 20.0),
        saturate: piece(settings.glass_saturation, 1.0, 2.252, 3.0),
        luminance: if dark { piece(settings.glass_tint, 1.0, 0.8, 0.6) } else { 1.0 },
        contrast: if dark { 1.0 } else { 0.9 },
        tint: if dark { rgb8(20, 20, 24).with_alpha(tint) } else { Color::WHITE.with_alpha(tint) },
        rim: 0.25,
        rim_width: 0.3,
        shade: 0.03,
        light: -135.0,
        rim_frost: 0.12,
        lens,
        wash: Color::TRANSPARENT,
        brightness: 1.0,
        shadow: None,
        solid: if dark { hex(0x202020) } else { hex(0xF3F3F3) },
        opaque: settings.reduce_transparency,
    }
}
