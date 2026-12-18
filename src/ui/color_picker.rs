// any color: a saturation and brightness field, a hue bar, hex, and an eyedropper for the screen
use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;

use super::animation::speed;
use super::widgets::{self, icon, FieldOptions, MENU_GAP, MENU_RADIUS, MENU_SLIDE};
use super::{spring_slot, sub, theme, Cursor, Id, Ui};
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::{ImageOptions, Shadow};
use crate::graphics::text::weight;
use crate::graphics::texture::Texture;
use crate::image::BYTES_PER_PIXEL;

const HUE_STOPS: u32 = 7;
const WHEEL_SIDE: u32 = 48;
const HUE_SECTORS: f32 = 6.0;

pub enum Picked {
    Color(Color),
    /// the eyedropper, the caller starts the screen pick
    FromScreen,
}

/// drawn around the rainbow dot when the color is one of its own
pub struct Ring {
    pub gap: f32,
    pub width: f32,
    pub color: Color,
}

#[derive(Default)]
struct Picker {
    /// hue, saturation, value, each 0 to 1
    hsv: [f32; 3],
    picked: Option<Picked>,
    typing: Option<String>,
}

struct Textures {
    /// white, the hue, black, black: bilinear between them is the whole field
    field: Texture,
    field_hue: f32,
    hues: Texture,
    wheel: Texture,
}

thread_local! {
    static PICKERS: RefCell<HashMap<Id, Picker>> = RefCell::new(HashMap::new());
    static TEXTURES: RefCell<Option<Textures>> = const { RefCell::new(None) };
}

/// before the gpu goes
pub fn release() {
    TEXTURES.with(|textures| *textures.borrow_mut() = None);
}

/// a color picked somewhere else, like the screen
pub fn deliver(owner: Id, color: Color) {
    with_picker(owner, |picker| picker.picked = Some(Picked::Color(color)));
}

/// what the picker picked since the last frame
pub fn take(owner: Id) -> Option<Picked> {
    PICKERS.with(|pickers| pickers.borrow_mut().get_mut(&owner).and_then(|picker| picker.picked.take()))
}

pub fn open(ui: &mut Ui, owner: Id, current: Color) {
    widgets::open_menu(ui, owner);
    with_picker(owner, |picker| {
        picker.hsv = to_hsv(current, picker.hsv);
        picker.typing = None;
    });
}

/// a rainbow dot that opens the picker, call it every frame; what it picked comes back through take
pub fn more_colors(ui: &mut Ui, owner: Id, slot: Rect, dot: f32, ring: Option<Ring>, current: Color) {
    const HOVER_GROW: f32 = 0.12;
    let theme = ui.theme;
    let response = ui.interact(owner, slot);
    let hover = ui.hover_amount(&response);
    let size = dot * (1.0 + HOVER_GROW * hover);
    let shown = Rect::centered(slot.center(), size, size);
    wheel(ui, shown);
    ui.painter.shape(shown, size * 0.5, Color::TRANSPARENT, Some((1.0, theme.stroke)), None, 1.0);
    if let Some(ring) = ring {
        let outer = size + 2.0 * ring.gap;
        let around = Rect::centered(slot.center(), outer, outer);
        ui.painter.shape(around, outer * 0.5, Color::TRANSPARENT, Some((ring.width, ring.color)), None, 1.0);
    }
    ui.tooltip(&response, "More colors");
    if response.clicked {
        if widgets::menu_open(ui, owner) {
            ui.state.popup = None;
        } else {
            open(ui, owner, current);
        }
    }
    popover(ui, owner, slot, current);
}

pub fn wheel(ui: &mut Ui, area: Rect) {
    with_textures(|textures| {
        let source = rect(0.0, 0.0, WHEEL_SIDE as f32, WHEEL_SIDE as f32);
        let options = ImageOptions { radius: area.width() * 0.5, ..Default::default() };
        ui.painter.image(&textures.wheel, area, source, &options);
    });
}

/// call it every frame while the owner shows, it draws only while open
pub fn popover(ui: &mut Ui, owner: Id, anchor: Rect, current: Color) {
    const WIDTH: f32 = 256.0;
    const PADDING: f32 = 12.0;
    const GAP: f32 = 12.0;
    const FIELD_HEIGHT: f32 = 152.0;
    const FIELD_RADIUS: f32 = 6.0;
    const HUE_HEIGHT: f32 = 12.0;
    const HUE_REACH: f32 = 6.0;
    const HEIGHT: f32 = PADDING + FIELD_HEIGHT + GAP + HUE_HEIGHT + GAP + theme::CONTROL_HEIGHT + PADDING;
    if !widgets::menu_open(ui, owner) {
        return;
    }
    ui.defer(move |ui| {
        let theme = ui.theme;
        let bounds = ui.painter.bounds();
        let below = anchor.y1 + MENU_GAP + HEIGHT <= bounds.y1 - MENU_GAP || anchor.y0 - MENU_GAP - HEIGHT < bounds.y0;
        let x = (anchor.center().x - WIDTH * 0.5).min(bounds.x1 - WIDTH - MENU_GAP).max(bounds.x0 + MENU_GAP);
        let y = if below { anchor.y1 + MENU_GAP } else { anchor.y0 - MENU_GAP - HEIGHT };
        let reveal = ui.spring_from(owner, spring_slot::MENU_REVEAL, 0.0, 1.0, speed::SNAPPY);
        let slide = (1.0 - reveal) * if below { -MENU_SLIDE } else { MENU_SLIDE };
        let shown = rect_at(x, y, WIDTH, HEIGHT).offset(point(0.0, slide));
        ui.block(sub(owner, "menu-blocker"), bounds);
        let outside = ui.input.pressed[0] || ui.input.pressed[1];
        if (outside && !shown.contains(ui.mouse())) || ui.input.key(VK_ESCAPE.0) {
            ui.state.popup = None;
            ui.state.active = sub(owner, "menu-blocker");
            return;
        }
        ui.backdrop_from_self();
        let glass = theme.popup;
        ui.painter.glass(shown, MENU_RADIUS, &glass, reveal);
        ui.block(sub(owner, "picker"), shown);

        let mut picker = PICKERS.with(|pickers| pickers.borrow_mut().remove(&owner)).unwrap_or_default();
        if from_hsv(picker.hsv).to_hex() != current.to_hex() {
            picker.hsv = to_hsv(current, picker.hsv);
        }
        let inner = shown.shrink(PADDING);
        let field = rect_at(inner.x0, inner.y0, inner.width(), FIELD_HEIGHT);
        let hue_bar = rect_at(inner.x0, field.y1 + GAP, inner.width(), HUE_HEIGHT);
        let row = rect_at(inner.x0, hue_bar.y1 + GAP, inner.width(), theme::CONTROL_HEIGHT);
        let mut changed = false;

        let mouse = ui.mouse();
        let field_response = ui.interact(sub(owner, "field"), field);
        if field_response.held {
            picker.hsv[1] = clamp01((mouse.x - field.x0) / field.width());
            picker.hsv[2] = 1.0 - clamp01((mouse.y - field.y0) / field.height());
            changed = true;
        }
        let hue_hit = rect(hue_bar.x0, hue_bar.y0 - HUE_REACH, hue_bar.x1, hue_bar.y1 + HUE_REACH);
        let hue_response = ui.interact(sub(owner, "hue"), hue_hit);
        if hue_response.held {
            picker.hsv[0] = clamp01((mouse.x - hue_bar.x0) / hue_bar.width());
            changed = true;
        }
        if field_response.hovered || hue_response.hovered {
            ui.set_cursor(Cursor::Hand);
        }

        let [hue, saturation, value] = picker.hsv;
        with_textures(|textures| {
            if textures.field_hue != hue {
                textures.field.upload(&graphics(), &field_pixels(hue), 2 * BYTES_PER_PIXEL as u32);
                textures.field_hue = hue;
            }
            // texel centre to texel centre, so the edges are the pure colors
            let field_source = rect(0.5, 0.5, 1.5, 1.5);
            let field_options = ImageOptions { radius: FIELD_RADIUS, opacity: reveal, ..Default::default() };
            ui.painter.image(&textures.field, field, field_source, &field_options);
            let hue_source = rect(0.5, 0.5, HUE_STOPS as f32 - 0.5, 0.5);
            let hue_options = ImageOptions { radius: HUE_HEIGHT * 0.5, opacity: reveal, ..Default::default() };
            ui.painter.image(&textures.hues, hue_bar, hue_source, &hue_options);
        });
        let color = from_hsv(picker.hsv);
        thumb(
            ui,
            point(field.x0 + saturation * field.width(), field.y0 + (1.0 - value) * field.height()),
            color,
            reveal,
        );
        thumb(ui, point(hue_bar.x0 + hue * hue_bar.width(), hue_bar.center().y), from_hsv([hue, 1.0, 1.0]), reveal);

        let button = rect_at(row.x0, row.y0, row.height(), row.height());
        if widgets::icon_button(ui, sub(owner, "eyedropper"), button, icon::EYEDROPPER, "Pick from the screen").clicked
        {
            picker.picked = Some(Picked::FromScreen);
            ui.state.popup = None;
        }
        let swatch = rect_at(button.x1 + PADDING * 0.5, row.y0, row.height(), row.height());
        ui.painter.shape(swatch, theme::CONTROL_RADIUS, color, Some((1.0, theme.stroke)), None, reveal);
        let hex_area = rect(swatch.x1 + PADDING * 0.5, row.y0, row.x1, row.y1);
        let hex_id = sub(owner, "hex");
        let mut text = picker.typing.take().filter(|_| ui.has_focus(hex_id)).unwrap_or_else(|| color.to_hex());
        let options = FieldOptions {
            placeholder: "#RRGGBB",
            style: theme::MONOSPACE.weight(weight::REGULAR),
            ..Default::default()
        };
        let response = widgets::text_field(ui, hex_id, hex_area, &mut text, &options);
        if response.changed {
            if let Some(parsed) = Color::from_hex(&text) {
                picker.hsv = to_hsv(parsed, picker.hsv);
                changed = true;
            }
        }
        if response.submitted {
            ui.state.popup = None;
        }
        picker.typing = Some(text);
        if changed {
            picker.picked = Some(Picked::Color(from_hsv(picker.hsv)));
        }
        PICKERS.with(|pickers| pickers.borrow_mut().insert(owner, picker));
    });
}

fn thumb(ui: &mut Ui, center: Point, color: Color, opacity: f32) {
    const SIZE: f32 = 16.0;
    const RING: f32 = 2.5;
    const SHADOW_OPACITY: f32 = 0.35;
    const SHADOW_SOFTNESS: f32 = 3.0;
    ui.painter.shape(
        Rect::centered(center, SIZE, SIZE),
        SIZE * 0.5,
        color,
        Some((RING, Color::WHITE)),
        Some(Shadow::new(SHADOW_OPACITY, 1.0, SHADOW_SOFTNESS)),
        opacity,
    );
}

fn with_picker(owner: Id, change: impl FnOnce(&mut Picker)) {
    PICKERS.with(|pickers| change(pickers.borrow_mut().entry(owner).or_default()));
}

fn with_textures(draw: impl FnOnce(&mut Textures)) {
    TEXTURES.with(|textures| {
        let mut textures = textures.borrow_mut();
        if textures.is_none() {
            *textures = Textures::new();
        }
        if let Some(textures) = textures.as_mut() {
            draw(textures);
        }
    });
}

impl Textures {
    fn new() -> Option<Textures> {
        let graphics = graphics();
        let stride = |width: u32| width * BYTES_PER_PIXEL as u32;
        let field = Texture::from_pixels(&graphics, 2, 2, &field_pixels(0.0), stride(2), false).ok()?;
        let hue_pixels: Vec<u8> =
            (0..HUE_STOPS).flat_map(|stop| bgra(from_hsv([stop as f32 / (HUE_STOPS - 1) as f32, 1.0, 1.0]))).collect();
        let hues = Texture::from_pixels(&graphics, HUE_STOPS, 1, &hue_pixels, stride(HUE_STOPS), false).ok()?;
        let wheel =
            Texture::from_pixels(&graphics, WHEEL_SIDE, WHEEL_SIDE, &wheel_pixels(), stride(WHEEL_SIDE), false).ok()?;
        Some(Textures { field, field_hue: 0.0, hues, wheel })
    }
}

fn field_pixels(hue: f32) -> Vec<u8> {
    [Color::WHITE, from_hsv([hue, 1.0, 1.0]), Color::BLACK, Color::BLACK].into_iter().flat_map(bgra).collect()
}

/// hue around, white in the middle
fn wheel_pixels() -> Vec<u8> {
    let radius = WHEEL_SIDE as f32 * 0.5;
    (0..WHEEL_SIDE * WHEEL_SIDE)
        .flat_map(|index| {
            let x = (index % WHEEL_SIDE) as f32 + 0.5 - radius;
            let y = (index / WHEEL_SIDE) as f32 + 0.5 - radius;
            let hue = y.atan2(x) / std::f32::consts::TAU;
            bgra(from_hsv([hue, clamp01(x.hypot(y) / radius), 1.0]))
        })
        .collect()
}

fn bgra(color: Color) -> [u8; BYTES_PER_PIXEL] {
    let byte = |channel: f32| (clamp01(channel) * 255.0).round() as u8;
    [byte(color.b), byte(color.g), byte(color.r), u8::MAX]
}

fn from_hsv([hue, saturation, value]: [f32; 3]) -> Color {
    // the sector offsets of red, green and blue
    const RED: f32 = 5.0;
    const GREEN: f32 = 3.0;
    const BLUE: f32 = 1.0;
    const PEAK: f32 = 4.0;
    let scaled = hue.rem_euclid(1.0) * HUE_SECTORS;
    let channel = |offset: f32| {
        let sector = (offset + scaled).rem_euclid(HUE_SECTORS);
        value - value * saturation * clamp01(sector.min(PEAK - sector))
    };
    rgba(channel(RED), channel(GREEN), channel(BLUE), 1.0)
}

/// grays and black keep the hue and saturation they had
fn to_hsv(color: Color, previous: [f32; 3]) -> [f32; 3] {
    // where green and blue start on the hue circle, in sectors
    const GREEN_START: f32 = 2.0;
    const BLUE_START: f32 = 4.0;
    let max = color.r.max(color.g).max(color.b);
    let spread = max - color.r.min(color.g).min(color.b);
    if max <= 0.0 {
        return [previous[0], previous[1], 0.0];
    }
    if spread <= 0.0 {
        return [previous[0], 0.0, max];
    }
    let sector = if max == color.r {
        (color.g - color.b) / spread
    } else if max == color.g {
        GREEN_START + (color.b - color.r) / spread
    } else {
        BLUE_START + (color.r - color.g) / spread
    };
    [(sector / HUE_SECTORS).rem_euclid(1.0), spread / max, max]
}
