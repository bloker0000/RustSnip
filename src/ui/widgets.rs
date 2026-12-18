use std::ops::RangeInclusive;
use std::rc::Rc;
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::animation::{speed, VISIBLE};
use super::theme::{self, CONTROL_RADIUS};
use super::{spring_slot, sub, Cursor, Id, Key, Response, Scroll, Ui, UiState};
use crate::geometry::*;
use crate::graphics::painter::Shadow;
use crate::graphics::text::{weight, Layout, TextStyle, UNLIMITED_LENGTH};
use crate::graphics::Graphics;

/// the windows default
const CARET_BLINK_MILLISECONDS: u64 = 530;
const WHEEL_SCROLL: f32 = 96.0;

pub mod icon {
    pub const SETTINGS: char = '\u{E713}';
    pub const CLOSE: char = '\u{E711}';
    pub const HISTORY: char = '\u{E81C}';
    pub const EYEDROPPER: char = '\u{EF3C}';
    pub const ZOOM_IN: char = '\u{E8A3}';
    pub const ZOOM_OUT: char = '\u{E71F}';
    pub const COPY: char = '\u{E8C8}';
    pub const SAVE: char = '\u{E74E}';
    pub const SAVE_AS: char = '\u{E792}';
    pub const EDIT: char = '\u{E70F}';
    pub const PIN: char = '\u{E718}';
    pub const TEXT: char = '\u{F683}';
    pub const DELETE: char = '\u{E74D}';
    pub const FOLDER: char = '\u{E838}';
    pub const OPEN_WITH: char = '\u{E7AC}';
    pub const CHECK: char = '\u{E73E}';
    pub const CHECKBOX: char = '\u{E73A}';
    pub const MORE: char = '\u{E712}';
    pub const CROP: char = '\u{E7A8}';
    pub const UNDO: char = '\u{E7A7}';
    pub const REDO: char = '\u{E7A6}';
    pub const HIGHLIGHT: char = '\u{E7E6}';
    pub const PEN: char = '\u{EDFB}';
    pub const FONT: char = '\u{E8D2}';
    pub const BLUR: char = '\u{EABE}';
    pub const CIRCLE: char = '\u{EA3A}';
    pub const SQUARE: char = '\u{E739}';
    pub const ERASE: char = '\u{ED62}';
    pub const MINIMIZE: char = '\u{E921}';
    pub const MAXIMIZE: char = '\u{E922}';
    pub const RESTORE: char = '\u{E923}';
    pub const CHROME_CLOSE: char = '\u{E8BB}';
    pub const CHEVRON_DOWN: char = '\u{E70D}';
    pub const CHEVRON_UP: char = '\u{E70E}';
    pub const SEARCH: char = '\u{E721}';
    pub const INFO: char = '\u{E946}';
    pub const KEYBOARD: char = '\u{E765}';
    pub const PERSONALIZE: char = '\u{E771}';
    pub const PICTURE: char = '\u{E8B9}';
    pub const REFRESH: char = '\u{E72C}';
    pub const TIMER: char = '\u{E916}';
    pub const CLIPPING: char = '\u{F406}';
    pub const SUCCESS: char = '\u{F13E}';
    pub const ERROR: char = '\u{F13D}';
    pub const ARROW: char = '\u{E8AD}';
    pub const LINE: char = '\u{E738}';
    pub const STEP: char = '\u{F146}';
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Standard,
    Accent,
    Danger,
}

pub fn button(ui: &mut Ui, id: Id, area: Rect, label: &str, glyph: Option<char>, kind: Kind) -> Response {
    const HOVER_LIGHTEN: f32 = 0.1;
    const PRESS_DARKEN: f32 = 0.08;
    const DANGER_FILL: f32 = 0.16;
    const DANGER_HOVER_FILL: f32 = 0.1;
    const ICON_GAP: f32 = 8.0;
    const PRESS_FADE: f32 = 0.25;
    let response = ui.interact(id, area);
    let hover = ui.hover_amount(&response);
    let press = ui.press_amount(&response);
    let theme = ui.theme;
    let (fill, text) = match kind {
        Kind::Accent => {
            (theme.accent.lerp(Color::WHITE, HOVER_LIGHTEN * hover - PRESS_DARKEN * press), theme.accent_text)
        }
        Kind::Danger => (theme.danger.alpha(DANGER_FILL + DANGER_HOVER_FILL * hover), theme.danger),
        Kind::Standard => (theme.fill.lerp(theme.fill_hover, hover).lerp(theme.fill_press, press), theme.text),
    };
    let border = if kind == Kind::Standard { Some((1.0, theme.stroke)) } else { None };
    ui.painter.shape(area, CONTROL_RADIUS, fill, border, None, 1.0);
    let style = theme::BODY.center();
    let text_width = if label.is_empty() { 0.0 } else { ui.text_size(label, &style).x };
    let gap = if glyph.is_some() && !label.is_empty() { ICON_GAP } else { 0.0 };
    let icon_width = if glyph.is_some() { GLYPH } else { 0.0 };
    let x = area.center().x - (text_width + gap + icon_width) * 0.5;
    let color = text.alpha(1.0 - PRESS_FADE * press);
    if let Some(glyph) = glyph {
        ui.painter.icon(glyph, point(x + icon_width * 0.5, area.center().y), GLYPH, color);
    }
    if !label.is_empty() {
        ui.painter.text(
            label,
            rect(x + icon_width + gap, area.y0, x + icon_width + gap + text_width + 1.0, area.y1),
            &theme::BODY,
            color,
        );
    }
    if response.hovered {
        ui.set_cursor(Cursor::Arrow);
    }
    response
}

pub fn icon_button(ui: &mut Ui, id: Id, area: Rect, glyph: char, tip: &str) -> Response {
    icon_button_styled(ui, id, area, glyph, tip, false, None, CONTROL_RADIUS)
}

#[allow(clippy::too_many_arguments)]
pub fn icon_button_styled(
    ui: &mut Ui,
    id: Id,
    area: Rect,
    glyph: char,
    tip: &str,
    on: bool,
    color: Option<Color>,
    radius: f32,
) -> Response {
    const ON_FILL: f32 = 0.8;
    const PRESS_SHRINK: f32 = 0.08;
    let response = ui.interact(id, area);
    let hover = ui.hover_amount(&response);
    let press = ui.press_amount(&response);
    let theme = ui.theme;
    let on_amount = ui.spring(id, spring_slot::ON, if on { 1.0 } else { 0.0 }, speed::QUICK);
    let fill = theme.fill_hover.alpha(hover.max(on_amount * ON_FILL)).lerp(theme.fill_press, press);
    ui.painter.shape(area, radius, fill, None, None, 1.0);
    let size = GLYPH * (1.0 - PRESS_SHRINK * press);
    let glyph_color =
        color.unwrap_or(theme.text).lerp(theme.accent, on_amount * if color.is_some() { 0.0 } else { 1.0 });
    ui.painter.icon(glyph, area.center(), size, glyph_color);
    if !tip.is_empty() {
        ui.tooltip(&response, tip);
    }
    response
}

pub const GLYPH: f32 = 16.0;

pub fn button_pill(
    ui: &mut Ui,
    owner: Id,
    top_right: Point,
    buttons: &[(char, &str, Option<Color>)],
    reveal: f32,
) -> Option<usize> {
    const BUTTON_SIZE: f32 = 30.0;
    const PADDING: f32 = 2.0;
    const SLIDE: f32 = 4.0;
    const FILL_ALPHA: f32 = 0.86;
    const SHADOW_OPACITY: f32 = 0.25;
    const SHADOW_SOFTNESS: f32 = 8.0;
    let theme = ui.theme;
    let width = 2.0 * PADDING + BUTTON_SIZE * buttons.len() as f32;
    let pill = rect_at(top_right.x - width, top_right.y - (1.0 - reveal) * SLIDE, width, BUTTON_SIZE + 2.0 * PADDING);
    ui.painter.shape(
        pill,
        CONTROL_RADIUS + PADDING,
        theme.solid.with_alpha(FILL_ALPHA * reveal),
        Some((1.0, theme.stroke)),
        Some(Shadow::new(SHADOW_OPACITY * reveal, 2.0, SHADOW_SOFTNESS)),
        1.0,
    );
    let mut out = None;
    for (i, (glyph, tip, color)) in buttons.iter().enumerate() {
        let button_area =
            rect_at(pill.x0 + PADDING + BUTTON_SIZE * i as f32, pill.y0 + PADDING, BUTTON_SIZE, BUTTON_SIZE);
        if icon_button_styled(ui, sub(owner, ("pill", i)), button_area, *glyph, tip, false, *color, CONTROL_RADIUS)
            .clicked
        {
            out = Some(i);
        }
    }
    out
}

pub fn toggle(ui: &mut Ui, id: Id, area: Rect, value: &mut bool) -> bool {
    const TRACK_WIDTH: f32 = 40.0;
    const TRACK_HEIGHT: f32 = 20.0;
    const TRACK_RADIUS: f32 = TRACK_HEIGHT * 0.5;
    const HOVER_LIGHTEN: f32 = 0.08;
    const KNOB: f32 = 12.0;
    const KNOB_PRESS_STRETCH: f32 = 3.0;
    let track = Rect::centered(point(area.x1 - TRACK_WIDTH * 0.5, area.center().y), TRACK_WIDTH, TRACK_HEIGHT);
    let response = ui.interact(id, area);
    let mut changed = false;
    if response.clicked {
        *value = !*value;
        changed = true;
    }
    let theme = ui.theme;
    let on_amount = ui.spring(id, 0, if *value { 1.0 } else { 0.0 }, speed::QUICK);
    let hover = ui.hover_amount(&response);
    let press = ui.press_amount(&response);
    let off_fill = theme.fill.lerp(theme.fill_hover, hover);
    let on_fill = theme.accent.lerp(Color::WHITE, HOVER_LIGHTEN * hover);
    ui.painter.shape(
        track,
        TRACK_RADIUS,
        off_fill.lerp(on_fill, on_amount),
        Some((1.0, theme.text2.alpha(1.0 - on_amount))),
        None,
        1.0,
    );
    let knob_height = KNOB + 2.0 * hover - 1.0 * press;
    let knob_width = knob_height + KNOB_PRESS_STRETCH * press;
    let x = lerp(track.x0 + TRACK_RADIUS, track.x1 - TRACK_RADIUS, on_amount)
        + (if on_amount > 0.5 { -1.0 } else { 1.0 }) * (knob_width - knob_height) * 0.5;
    let knob = Rect::centered(point(x, track.center().y), knob_width, knob_height);
    let knob_color = theme.text2.lerp(theme.accent_text, on_amount);
    ui.painter.shape(knob, knob_height * 0.5, knob_color, None, None, 1.0);
    changed
}

pub fn slider(ui: &mut Ui, id: Id, area: Rect, value: &mut f32, range: RangeInclusive<f32>, step: f32) -> bool {
    const THUMB: f32 = 20.0;
    const THUMB_RADIUS: f32 = THUMB * 0.5;
    const EPSILON: f32 = 1e-6;
    const DARK_LIGHTEN: f32 = 0.12;
    const SHADOW_OPACITY: f32 = 0.2;
    const SHADOW_SOFTNESS: f32 = 3.0;
    const DOT: f32 = 12.0;
    const DOT_HOVER_GROW: f32 = 2.5;
    const DOT_PRESS_SHRINK: f32 = 3.0;
    let (min, max) = range.into_inner();
    let response = ui.interact(id, area);
    let theme = ui.theme;
    let track = rect(area.x0 + THUMB_RADIUS, area.center().y - 2.0, area.x1 - THUMB_RADIUS, area.center().y + 2.0);
    let mut changed = false;
    if response.held {
        let fraction = clamp01((ui.mouse().x - track.x0) / track.width().max(1.0));
        let mut picked = lerp(min, max, fraction);
        if step > 0.0 {
            picked = (picked / step).round() * step;
        }
        picked = picked.clamp(min, max);
        if (picked - *value).abs() > EPSILON {
            *value = picked;
            changed = true;
        }
    }
    let target_fraction = clamp01((*value - min) / (max - min).max(EPSILON));
    let fraction = ui.spring(id, 0, target_fraction, speed::SNAPPY);
    let hover = ui.hover_amount(&response);
    let press = ui.press_amount(&response);
    ui.painter.shape(track, 2.0, theme.text3, None, None, 1.0);
    let x = lerp(track.x0, track.x1, fraction);
    ui.painter.shape(rect(track.x0, track.y0, x, track.y1), 2.0, theme.accent, None, None, 1.0);
    let outer = Rect::centered(point(x, track.center().y), THUMB, THUMB);
    ui.painter.shape(
        outer,
        THUMB_RADIUS,
        theme.solid.lerp(Color::WHITE, if theme.dark { DARK_LIGHTEN } else { 0.0 }),
        Some((1.0, theme.stroke)),
        Some(Shadow::new(SHADOW_OPACITY, 1.0, SHADOW_SOFTNESS)),
        1.0,
    );
    let inner = DOT + DOT_HOVER_GROW * hover - DOT_PRESS_SHRINK * press;
    ui.painter.shape(Rect::centered(outer.center(), inner, inner), inner * 0.5, theme.accent, None, None, 1.0);
    if response.hovered || response.held {
        ui.set_cursor(Cursor::Hand);
    }
    changed
}

pub fn slider_labeled(
    ui: &mut Ui,
    id: Id,
    area: Rect,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    text: &str,
) -> bool {
    const LABEL_WIDTH: f32 = 56.0;
    const LABEL_GAP: f32 = 6.0;
    let (label, rest) = area.take_left(LABEL_WIDTH);
    ui.painter.text(text, label, &theme::BODY.right(), ui.theme.text2);
    slider(ui, id, rect(rest.x0 + LABEL_GAP, rest.y0, rest.x1, rest.y1), value, range, step)
}

pub struct MenuItem {
    pub label: String,
    pub glyph: Option<char>,
    pub swatch: Option<Color>,
    pub hint: String,
    pub checked: bool,
    pub danger: bool,
    pub separator_before: bool,
}

impl MenuItem {
    pub fn new(label: impl Into<String>) -> MenuItem {
        MenuItem {
            label: label.into(),
            glyph: None,
            swatch: None,
            hint: String::new(),
            checked: false,
            danger: false,
            separator_before: false,
        }
    }
    pub fn glyph(mut self, glyph: char) -> MenuItem {
        self.glyph = Some(glyph);
        self
    }
    pub fn swatch(mut self, color: Color) -> MenuItem {
        self.swatch = Some(color);
        self
    }
    pub fn hint(mut self, hint: impl Into<String>) -> MenuItem {
        self.hint = hint.into();
        self
    }
    pub fn checked(mut self, checked: bool) -> MenuItem {
        self.checked = checked;
        self
    }
    pub fn danger(mut self) -> MenuItem {
        self.danger = true;
        self
    }
    pub fn separator(mut self) -> MenuItem {
        self.separator_before = true;
        self
    }
}

pub const MENU_ROW: f32 = 32.0;
pub const MENU_PADDING: f32 = 4.0;
const MENU_SEPARATOR: f32 = 9.0;
pub const MENU_GAP: f32 = 4.0;
pub const MENU_RADIUS: f32 = 8.0;
pub const MENU_SLIDE: f32 = 8.0;
pub const MENU_GLYPH_CENTER: f32 = 20.0;
pub const MENU_TEXT_AFTER_GLYPH: f32 = 40.0;
pub const MENU_TEXT_INSET: f32 = 12.0;
pub const MENU_HINT_GAP: f32 = 12.0;
pub const MENU_LINE_INSET: f32 = 8.0;

pub fn menu_height(items: &[MenuItem]) -> f32 {
    2.0 * MENU_PADDING
        + items.iter().map(|item| MENU_ROW + if item.separator_before { MENU_SEPARATOR } else { 0.0 }).sum::<f32>()
}

/// the choice comes back through take_pick(owner)
pub fn open_menu(ui: &mut Ui, owner: Id) {
    ui.state.popup = Some(owner);
    ui.spring_set(owner, spring_slot::MENU_REVEAL, 0.0);
}

pub fn menu_open(ui: &Ui, owner: Id) -> bool {
    ui.state.popup == Some(owner)
}

/// call it every frame while the owner shows
pub fn menu(ui: &mut Ui, owner: Id, anchor: Rect, width: f32, items: Vec<MenuItem>) {
    if ui.state.popup != Some(owner) {
        return;
    }
    ui.defer(move |ui| {
        let bounds = ui.painter.bounds();
        let height = menu_height(&items);
        let below = anchor.y1 + MENU_GAP + height <= bounds.y1 - MENU_GAP || anchor.y0 - MENU_GAP - height < bounds.y0;
        let x = anchor.x0.min(bounds.x1 - width - MENU_GAP).max(bounds.x0 + MENU_GAP);
        let y = if below { anchor.y1 + MENU_GAP } else { anchor.y0 - MENU_GAP - height };
        let placed = rect_at(x, y, width, height);
        let reveal = ui.spring_from(owner, spring_slot::MENU_REVEAL, 0.0, 1.0, speed::SNAPPY);
        let slide = (1.0 - reveal) * if below { -MENU_SLIDE } else { MENU_SLIDE };
        let shown = placed.offset(point(0.0, slide));
        ui.block(sub(owner, "menu-blocker"), ui.painter.bounds());
        let outside = ui.input.pressed[0] || ui.input.pressed[1];
        if (outside && !shown.contains(ui.mouse())) || ui.input.key(VK_ESCAPE.0) {
            ui.state.popup = None;
            ui.state.active = sub(owner, "menu-blocker");
            return;
        }
        ui.backdrop_from_self();
        let glass = ui.theme.popup;
        ui.painter.glass(shown, MENU_RADIUS, &glass, reveal);
        if let Some(i) = menu_list(ui, owner, shown, &items, reveal) {
            ui.state.pick = Some((owner, i));
            ui.state.popup = None;
        }
    });
}

pub fn menu_list(ui: &mut Ui, owner: Id, area: Rect, items: &[MenuItem], reveal: f32) -> Option<usize> {
    const LINE_TOP: f32 = 4.0;
    const LINE_BOTTOM: f32 = LINE_TOP + 1.0;
    const ROW_RADIUS: f32 = 4.0;
    const SWATCH: f32 = 14.0;
    const SWATCH_RADIUS: f32 = SWATCH * 0.5;
    const CHECK_WIDTH: f32 = 22.0;
    const CHECK_CENTER: f32 = 16.0;
    const CHECK_SIZE: f32 = 14.0;
    let theme = ui.theme;
    ui.block(sub(owner, "menu"), area);
    let mut picked = None;
    let mut y = area.y0 + MENU_PADDING;
    for (i, item) in items.iter().enumerate() {
        if item.separator_before {
            ui.painter.fill(
                rect(area.x0 + MENU_LINE_INSET, y + LINE_TOP, area.x1 - MENU_LINE_INSET, y + LINE_BOTTOM),
                theme.divider.alpha(reveal),
            );
            y += MENU_SEPARATOR;
        }
        let row = rect(area.x0 + MENU_PADDING, y, area.x1 - MENU_PADDING, y + MENU_ROW);
        let response = ui.interact(sub(owner, ("item", i)), row);
        let hover = ui.hover_amount(&response);
        ui.painter.shape(row, ROW_RADIUS, theme.fill_hover.alpha(hover * reveal), None, None, 1.0);
        let color = if item.danger { theme.danger } else { theme.text }.alpha(reveal);
        let mut text_x = row.x0 + MENU_TEXT_INSET;
        let glyph_center = point(row.x0 + MENU_GLYPH_CENTER, row.center().y);
        if let Some(glyph) = item.glyph {
            ui.painter.icon(glyph, glyph_center, GLYPH, color);
            text_x = row.x0 + MENU_TEXT_AFTER_GLYPH;
        } else if let Some(color) = item.swatch {
            ui.painter.shape(
                Rect::centered(glyph_center, SWATCH, SWATCH),
                SWATCH_RADIUS,
                color,
                Some((1.0, theme.stroke)),
                None,
                reveal,
            );
            text_x = row.x0 + MENU_TEXT_AFTER_GLYPH;
        }
        let check_width = if item.checked { CHECK_WIDTH } else { 0.0 };
        if item.checked {
            ui.painter.icon(
                icon::CHECK,
                point(row.x1 - CHECK_CENTER, row.center().y),
                CHECK_SIZE,
                theme.accent.alpha(reveal),
            );
        }
        let hint_width =
            if item.hint.is_empty() { 0.0 } else { ui.text_size(&item.hint, &theme::CAPTION).x + MENU_HINT_GAP };
        ui.painter.text(
            &item.label,
            rect(text_x, row.y0, row.x1 - MENU_TEXT_INSET - hint_width - check_width, row.y1),
            &theme::BODY,
            color,
        );
        if !item.hint.is_empty() {
            let hint_area =
                rect(row.x1 - MENU_TEXT_INSET - hint_width - check_width, row.y0, row.x1 - MENU_TEXT_INSET, row.y1);
            ui.painter.text(&item.hint, hint_area, &theme::CAPTION.right(), theme.text3.alpha(reveal));
        }
        if response.clicked {
            picked = Some(i);
        }
        y += MENU_ROW;
    }
    picked
}

pub fn dropdown(ui: &mut Ui, id: Id, area: Rect, options: &[&str], selected: &mut usize) -> bool {
    const TEXT_INSET: f32 = 12.0;
    const CHEVRON_ROOM: f32 = 34.0;
    const CHEVRON_CENTER: f32 = 18.0;
    const CHEVRON_SIZE: f32 = 11.0;
    const MIN_MENU_WIDTH: f32 = 160.0;
    let mut changed = false;
    if let Some(i) = ui.take_pick(id) {
        if i != *selected {
            *selected = i;
            changed = true;
        }
    }
    let response = ui.interact(id, area);
    let hover = ui.hover_amount(&response);
    let press = ui.press_amount(&response);
    let theme = ui.theme;
    let open = menu_open(ui, id);
    let fill = theme.fill.lerp(theme.fill_hover, hover.max(if open { 1.0 } else { 0.0 })).lerp(theme.fill_press, press);
    ui.painter.shape(area, CONTROL_RADIUS, fill, Some((1.0, theme.stroke)), None, 1.0);
    let label = options.get(*selected).copied().unwrap_or("");
    ui.painter.text(
        label,
        rect(area.x0 + TEXT_INSET, area.y0, area.x1 - CHEVRON_ROOM, area.y1),
        &theme::BODY,
        theme.text,
    );
    let flip = ui.spring(id, spring_slot::FLIP, if open { 1.0 } else { 0.0 }, speed::QUICK);
    let chevron = if flip > 0.5 { icon::CHEVRON_UP } else { icon::CHEVRON_DOWN };
    ui.painter.icon(chevron, point(area.x1 - CHEVRON_CENTER, area.center().y + 1.0 * press), CHEVRON_SIZE, theme.text2);
    if response.clicked {
        if open {
            ui.state.popup = None;
        } else {
            open_menu(ui, id);
        }
    }
    let items = options.iter().enumerate().map(|(i, option)| MenuItem::new(*option).checked(i == *selected)).collect();
    menu(ui, id, area, area.width().max(MIN_MENU_WIDTH), items);
    changed
}

pub struct FieldOptions<'s> {
    pub placeholder: &'s str,
    pub glyph: Option<char>,
    pub style: TextStyle,
    pub clear_button: bool,
}

impl Default for FieldOptions<'_> {
    fn default() -> Self {
        FieldOptions { placeholder: "", glyph: None, style: theme::BODY, clear_button: false }
    }
}

#[derive(Default)]
pub struct FieldResponse {
    pub changed: bool,
    pub submitted: bool,
    pub focused: bool,
}

fn utf16_length(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

fn byte_at_utf16(text: &str, position: u32) -> usize {
    let mut units = 0u32;
    for (i, character) in text.char_indices() {
        if units >= position {
            return i;
        }
        units += character.len_utf16() as u32;
    }
    text.len()
}

fn previous_boundary(text: &str, i: usize) -> usize {
    text[..i].char_indices().next_back().map_or(0, |(j, _)| j)
}

fn next_boundary(text: &str, i: usize) -> usize {
    text[i..].chars().next().map_or(text.len(), |character| i + character.len_utf8())
}

fn word_left(text: &str, i: usize) -> usize {
    let mut j = i;
    while j > 0 && text[..j].ends_with(char::is_whitespace) {
        j = previous_boundary(text, j);
    }
    while j > 0 && !text[..j].ends_with(char::is_whitespace) {
        j = previous_boundary(text, j);
    }
    j
}

fn word_right(text: &str, i: usize) -> usize {
    let mut j = i;
    while j < text.len() && !text[j..].starts_with(char::is_whitespace) {
        j = next_boundary(text, j);
    }
    while j < text.len() && text[j..].starts_with(char::is_whitespace) {
        j = next_boundary(text, j);
    }
    j
}

pub fn text_field(ui: &mut Ui, id: Id, area: Rect, text: &mut String, options: &FieldOptions) -> FieldResponse {
    const TEXT_INSET: f32 = 12.0;
    const GLYPH_COLUMN: f32 = 40.0;
    const CLEAR_COLUMN: f32 = 36.0;
    const CLEAR_CENTER: f32 = 18.0;
    const CLEAR_WIDTH: f32 = 28.0;
    const CLEAR_VERTICAL_INSET: f32 = 8.0;
    let mut out = FieldResponse::default();
    let response = ui.interact(id, area);
    let pad_left = if options.glyph.is_some() { GLYPH_COLUMN } else { TEXT_INSET };
    let pad_right = if options.clear_button && !text.is_empty() { CLEAR_COLUMN } else { TEXT_INSET };
    let inner = rect(area.x0 + pad_left, area.y0, area.x1 - pad_right, area.y1);
    if response.hovered {
        ui.set_cursor(Cursor::IBeam);
    }
    if response.pressed {
        press_field(ui, id, text, inner.x0, &options.style, response.double_clicked);
    }
    ui.keep_focus(id);
    let focused = ui.has_focus(id);
    out.focused = focused;
    if focused {
        edit_field(ui, id, text, inner.x0, &options.style, &mut out);
    }
    field_frame(ui, id, area, &response, focused, options.glyph);
    field_text(ui, area, inner, text, options, focused);
    if options.clear_button && !text.is_empty() {
        let clear_area = Rect::centered(
            point(area.x1 - CLEAR_CENTER, area.center().y),
            CLEAR_WIDTH,
            area.height() - CLEAR_VERTICAL_INSET,
        );
        if icon_button(ui, sub(id, "clear"), clear_area, icon::CLOSE, "").clicked {
            text.clear();
            out.changed = true;
            ui.take_focus(id);
        }
    }
    out
}

fn line_layout(graphics: &Graphics, style: &TextStyle, content: &str) -> Option<Rc<Layout>> {
    graphics.text.layout(content, &style.font(style.font), UNLIMITED_LENGTH)
}

fn byte_at_x(graphics: &Graphics, style: &TextStyle, content: &str, x: f32) -> usize {
    match line_layout(graphics, style, content) {
        Some(text_layout) => byte_at_utf16(content, graphics.text.hit(&text_layout, x)),
        None => 0,
    }
}

fn press_field(ui: &mut Ui, id: Id, text: &str, left: f32, style: &TextStyle, double_clicked: bool) {
    let fresh = !ui.has_focus(id);
    ui.take_focus(id);
    let scroll = if fresh { 0.0 } else { ui.state.edit.scroll };
    let position = byte_at_x(ui.painter.graphics, style, text, ui.mouse().x - left + scroll);
    let edit = &mut ui.state.edit;
    if fresh || edit.id != id {
        *edit = super::TextEdit { id, ..Default::default() };
    }
    edit.cursor = position;
    if !ui.input.modifiers.shift {
        edit.anchor = position;
    }
    edit.dragging = true;
    if double_clicked {
        edit.anchor = 0;
        edit.cursor = text.len();
    }
    edit.blink = Some(ui.now);
}

fn edit_field(ui: &mut Ui, id: Id, text: &mut String, left: f32, style: &TextStyle, out: &mut FieldResponse) {
    if ui.state.edit.id != id {
        ui.state.edit = super::TextEdit { id, cursor: text.len(), anchor: 0, ..Default::default() };
    }
    if ui.state.edit.dragging {
        if ui.input.down[0] {
            let scroll = ui.state.edit.scroll;
            ui.state.edit.cursor = byte_at_x(ui.painter.graphics, style, text, ui.mouse().x - left + scroll);
        } else {
            ui.state.edit.dragging = false;
        }
    }
    let edit = &mut ui.state.edit;
    edit.cursor = edit.cursor.min(text.len());
    edit.anchor = edit.anchor.min(text.len());
    let mut moved = false;
    let input = ui.input;
    for character in &input.chars {
        if character.is_control() {
            continue;
        }
        let (start, end) = (edit.cursor.min(edit.anchor), edit.cursor.max(edit.anchor));
        text.replace_range(start..end, &character.to_string());
        edit.cursor = start + character.len_utf8();
        edit.anchor = edit.cursor;
        out.changed = true;
        moved = true;
    }
    for key in &input.keys {
        if edit_key(ui.state, text, key, out) {
            moved = true;
        }
    }
    if moved {
        ui.state.edit.blink = Some(ui.now);
    }
}

fn edit_key(state: &mut UiState, text: &mut String, key: &Key, out: &mut FieldResponse) -> bool {
    let edit = &mut state.edit;
    let shift = key.modifiers.shift;
    let ctrl = key.modifiers.ctrl;
    let has_selection = edit.cursor != edit.anchor;
    let (start, end) = (edit.cursor.min(edit.anchor), edit.cursor.max(edit.anchor));
    match VIRTUAL_KEY(key.virtual_key) {
        VK_BACK => {
            if has_selection {
                text.replace_range(start..end, "");
                edit.cursor = start;
            } else if edit.cursor > 0 {
                let from = if ctrl { word_left(text, edit.cursor) } else { previous_boundary(text, edit.cursor) };
                text.replace_range(from..edit.cursor, "");
                edit.cursor = from;
            }
            edit.anchor = edit.cursor;
            out.changed = true;
        }
        VK_DELETE => {
            if has_selection {
                text.replace_range(start..end, "");
                edit.cursor = start;
            } else if edit.cursor < text.len() {
                let to = if ctrl { word_right(text, edit.cursor) } else { next_boundary(text, edit.cursor) };
                text.replace_range(edit.cursor..to, "");
            }
            edit.anchor = edit.cursor;
            out.changed = true;
        }
        VK_LEFT => {
            edit.cursor = if has_selection && !shift {
                start
            } else if ctrl {
                word_left(text, edit.cursor)
            } else {
                previous_boundary(text, edit.cursor)
            };
            if !shift {
                edit.anchor = edit.cursor;
            }
        }
        VK_RIGHT => {
            edit.cursor = if has_selection && !shift {
                end
            } else if ctrl {
                word_right(text, edit.cursor)
            } else {
                next_boundary(text, edit.cursor)
            };
            if !shift {
                edit.anchor = edit.cursor;
            }
        }
        VK_HOME | VK_END => {
            edit.cursor = if VIRTUAL_KEY(key.virtual_key) == VK_HOME { 0 } else { text.len() };
            if !shift {
                edit.anchor = edit.cursor;
            }
        }
        VK_RETURN => out.submitted = true,
        VK_ESCAPE => {
            state.focus = 0;
        }
        _ if ctrl && key.virtual_key == b'A' as u16 => {
            edit.anchor = 0;
            edit.cursor = text.len();
        }
        _ if ctrl && (key.virtual_key == b'C' as u16 || key.virtual_key == b'X' as u16) => {
            if has_selection {
                crate::clipboard::set_text(&text[start..end]);
                if key.virtual_key == b'X' as u16 {
                    text.replace_range(start..end, "");
                    edit.cursor = start;
                    edit.anchor = start;
                    out.changed = true;
                }
            }
        }
        _ if ctrl && key.virtual_key == b'V' as u16 => {
            if let Some(paste) = crate::clipboard::get_text() {
                let paste: String = paste.chars().filter(|candidate| !candidate.is_control()).collect();
                text.replace_range(start..end, &paste);
                edit.cursor = start + paste.len();
                edit.anchor = edit.cursor;
                out.changed = true;
            }
        }
        _ => return false,
    }
    true
}

fn field_frame(ui: &mut Ui, id: Id, area: Rect, response: &Response, focused: bool, glyph: Option<char>) {
    const FOCUSED_DARK: Color = rgba(0.0, 0.0, 0.0, 0.28);
    const FOCUSED_LIGHT: Color = rgba(1.0, 1.0, 1.0, 0.85);
    const LINE_FROM: f32 = 0.4;
    const LINE_GROWTH: f32 = 0.6;
    const GLYPH_CENTER: f32 = 20.0;
    let theme = ui.theme;
    let hover = ui.hover_amount(response);
    let focus_amount = ui.spring(id, spring_slot::FOCUS, if focused { 1.0 } else { 0.0 }, speed::QUICK);
    let fill = theme
        .fill
        .lerp(theme.fill_hover, hover * (1.0 - focus_amount))
        .lerp(if theme.dark { FOCUSED_DARK } else { FOCUSED_LIGHT }, focus_amount);
    ui.painter.shape(area, CONTROL_RADIUS, fill, Some((1.0, theme.stroke)), None, 1.0);
    if focus_amount > VISIBLE {
        let line_width = area.width() * (LINE_FROM + LINE_GROWTH * focus_amount);
        let line = Rect::centered(point(area.center().x, area.y1 - 1.0), line_width, 2.0);
        ui.painter.shape(line, 1.0, theme.accent.alpha(focus_amount), None, None, 1.0);
    }
    if let Some(glyph) = glyph {
        ui.painter.icon(glyph, point(area.x0 + GLYPH_CENTER, area.center().y), GLYPH, theme.text2);
    }
}

fn field_text(ui: &mut Ui, area: Rect, inner: Rect, text: &str, options: &FieldOptions, focused: bool) {
    const LINE_HEIGHT: f32 = 1.33;
    const END_ROOM: f32 = 4.0;
    const SELECTION_ALPHA: f32 = 0.38;
    let theme = ui.theme;
    let style = options.style;
    let graphics = ui.painter.graphics;
    let layout = line_layout(graphics, &style, text);
    let text_height = layout.as_ref().map_or(style.size * LINE_HEIGHT, |text_layout| text_layout.height);
    let text_y = area.center().y - text_height * 0.5;
    if focused {
        if let Some(text_layout) = &layout {
            let edit = &ui.state.edit;
            let caret = graphics.text.caret_x(text_layout, utf16_length(&text[..edit.cursor]));
            let mut scroll = edit.scroll;
            if caret - scroll > inner.width() - 2.0 {
                scroll = caret - inner.width() + 2.0;
            }
            if caret - scroll < 0.0 {
                scroll = caret;
            }
            scroll = scroll.clamp(0.0, (text_layout.width - inner.width() + END_ROOM).max(0.0));
            ui.state.edit.scroll = scroll;
        }
    }
    let scroll = if focused { ui.state.edit.scroll } else { 0.0 };
    ui.push_clip(inner.inflate(1.0, 0.0));
    if text.is_empty() {
        if !options.placeholder.is_empty() {
            ui.painter.text(options.placeholder, inner, &style, theme.text3);
        }
    } else if let Some(text_layout) = &layout {
        if focused && ui.state.edit.cursor != ui.state.edit.anchor {
            let edit = &ui.state.edit;
            let (start, end) = (edit.cursor.min(edit.anchor), edit.cursor.max(edit.anchor));
            let x0 = graphics.text.caret_x(text_layout, utf16_length(&text[..start]));
            let x1 = graphics.text.caret_x(text_layout, utf16_length(&text[..end]));
            let selection = rect(inner.x0 + x0 - scroll, text_y, inner.x0 + x1 - scroll, text_y + text_height);
            ui.painter.shape(selection, 2.0, theme.accent.alpha(SELECTION_ALPHA), None, None, 1.0);
        }
        ui.painter.text_at(text, point(inner.x0 - scroll, text_y), &style, theme.text);
    }
    if focused && ui.input.focused {
        let since = ui.state.edit.blink.unwrap_or(ui.now);
        let milliseconds = ui.now.duration_since(since).as_millis() as u64;
        let visible = (milliseconds / CARET_BLINK_MILLISECONDS).is_multiple_of(2);
        ui.wake_in(Duration::from_millis(CARET_BLINK_MILLISECONDS - milliseconds % CARET_BLINK_MILLISECONDS));
        if visible {
            let caret = layout.as_ref().map_or(0.0, |text_layout| {
                graphics.text.caret_x(text_layout, utf16_length(&text[..ui.state.edit.cursor.min(text.len())]))
            });
            let x = (inner.x0 + caret - scroll).round();
            ui.painter.fill(rect(x, text_y + 1.0, x + 1.0, text_y + text_height - 1.0), theme.text);
        }
    }
    ui.pop_clip();
}

pub fn keycaps(ui: &mut Ui, parts: &[String], left: f32, center_y: f32, color: Color) {
    const CAP_PADDING: f32 = 14.0;
    const CAP_HALF_HEIGHT: f32 = 12.0;
    const CAP_RADIUS: f32 = 4.0;
    const CAP_GAP: f32 = 4.0;
    let theme = ui.theme;
    let style = theme::CAPTION.weight(weight::SEMIBOLD);
    let mut x = left;
    for part in parts {
        let width = ui.text_size(part, &style).x + CAP_PADDING;
        let cap = rect(x, center_y - CAP_HALF_HEIGHT, x + width, center_y + CAP_HALF_HEIGHT);
        ui.painter.shape(cap, CAP_RADIUS, theme.fill_hover, Some((1.0, theme.stroke)), None, 1.0);
        ui.painter.text(part, cap, &style.center(), color);
        x += width + CAP_GAP;
    }
}

pub fn card(ui: &mut Ui, area: Rect) {
    const RADIUS: f32 = 8.0;
    let theme = ui.theme;
    ui.painter.shape(area, RADIUS, theme.fill, Some((1.0, theme.divider)), None, 1.0);
}

/// content returns the height it used
pub fn scroll_area(ui: &mut Ui, id: Id, area: Rect, content: impl FnOnce(&mut Ui, f32) -> f32) {
    const LANE_LEFT: f32 = 12.0;
    const LANE_INSET: f32 = 4.0;
    const NEAR: f32 = 16.0;
    const WIDE: f32 = 6.0;
    const IDLE_ALPHA: f32 = 0.35;
    const MIN_LENGTH: f32 = 28.0;
    let mut state = ui.state.scrolls.get(&id).copied().unwrap_or(Scroll {
        offset: super::animation::Spring::new(0.0),
        content: 0.0,
        view: area.height(),
        bar_drag: None,
    });
    let max = (state.content - area.height()).max(0.0);
    state.offset.target = state.offset.target.clamp(0.0, max);
    let speed = ui.theme.speed;
    if speed > 0.0 {
        state.offset.step(ui.frame_seconds, speed::QUICK * speed.sqrt());
    } else {
        state.offset.set(state.offset.target);
    }
    if !state.offset.settled() {
        ui.animate();
    }
    let offset = state.offset.value;
    ui.push_clip(area);
    let used = content(ui, area.y0 - offset);
    ui.pop_clip();
    state.content = used;
    state.view = area.height();

    let wheel = ui.wheel();
    if wheel != 0.0 && ui.mouse_in(area) && max > 0.0 {
        state.offset.target = (state.offset.target - wheel * WHEEL_SCROLL).clamp(0.0, max);
        ui.take_wheel();
        ui.animate();
    }

    let max = (used - area.height()).max(0.0);
    if max > 0.0 {
        let zone = rect(area.x1 - LANE_LEFT, area.y0 + LANE_INSET, area.x1 - 2.0, area.y1 - LANE_INSET);
        let response = ui.interact(sub(id, "bar"), zone);
        let near = ui.mouse_in(area.take_right(NEAR).0) || response.held;
        let width = ui.spring(id, spring_slot::SCROLLBAR_WIDTH, if near { WIDE } else { 2.0 }, speed::QUICK);
        let show = ui.spring(
            id,
            spring_slot::SCROLLBAR_SHOWN,
            if ui.mouse_in(area) || response.held { 1.0 } else { IDLE_ALPHA },
            speed::SMOOTH,
        );
        let length = (area.height() / used * zone.height()).max(MIN_LENGTH);
        let travel = zone.height() - length;
        let fraction = clamp01(state.offset.value / max);
        let y = zone.y0 + travel * fraction;
        if response.pressed {
            state.bar_drag = Some((ui.mouse().y, state.offset.target));
        }
        if let Some((y0, from)) = state.bar_drag {
            if response.held && travel > 0.0 {
                state.offset.target = (from + (ui.mouse().y - y0) / travel * max).clamp(0.0, max);
                state.offset.set(state.offset.target);
            } else {
                state.bar_drag = None;
            }
        }
        let theme = ui.theme;
        let bar = rect(zone.x1 - width - 1.0, y, zone.x1 - 1.0, y + length);
        ui.painter.shape(bar, width * 0.5, theme.text2.alpha(show), None, None, 1.0);
    }
    ui.state.scrolls.insert(id, state);
}

pub fn scroll_to(ui: &mut Ui, id: Id, y: f32) {
    if let Some(scroll) = ui.state.scrolls.get_mut(&id) {
        scroll.offset.target = y.max(0.0);
    }
}

pub fn ring(ui: &mut Ui, center: Point, radius: f32, progress: f32, width: f32, color: Color) {
    const EMPTY: f32 = 0.001;
    const STEPS: f32 = 48.0;
    let progress = clamp01(progress);
    if progress <= EMPTY {
        return;
    }
    let steps = (STEPS * progress).ceil().max(2.0) as usize;
    let start = -std::f32::consts::FRAC_PI_2;
    let points: Vec<Point> = (0..=steps)
        .map(|i| {
            let angle = start + std::f32::consts::TAU * progress * i as f32 / steps as f32;
            point(center.x + radius * angle.cos(), center.y + radius * angle.sin())
        })
        .collect();
    ui.painter.polyline(&points, width, color, false);
}
