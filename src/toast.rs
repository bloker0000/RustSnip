// the card after a snip
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::RECT;

use crate::app::{Command, Context};
use crate::capture::{self, Monitor};
use crate::export::SnipInfo;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::ImageOptions;
use crate::graphics::texture::Texture;
use crate::image::{Image, BYTES_PER_PIXEL};
use crate::settings::{Corner, ThumbnailClick};
use crate::ui::animation::{ease_out_back, speed, MAX_FRAME_SECONDS, VISIBLE};
use crate::ui::widgets::{self, icon};
use crate::ui::{id, sub, theme, Cursor, Ui, UiState};
use crate::window::{Style, Window, WindowOptions};

pub const MARGIN: f32 = 24.0;
const WIDTH: f32 = 344.0;
const PADDING: f32 = 12.0;
const THUMBNAIL_MAX_HEIGHT: f32 = 196.0;
const BUTTON_HEIGHT: f32 = 36.0;
const GAP: f32 = 12.0;
const CLOSE_DIAMETER: f32 = 30.0;
const NOTE_GLYPH_X: f32 = 28.0;
const NOTE_TEXT_X: f32 = 52.0;
const NOTE_SECONDS: f32 = 3.5;
const BUTTONS_GAP: f32 = 8.0;

#[derive(Clone, Copy)]
enum SnipButton {
    Edit,
    Pin,
    CopyText,
    SaveAs,
    ShowInFolder,
    Delete,
}

#[expect(clippy::large_enum_variant, reason = "a toast holds one, so the size doesn't matter")]
pub enum Body {
    Snip {
        image: Arc<Image>,
        texture: Option<Texture>,
        info: SnipInfo,
        /// names the snip until its files are written
        key: String,
        id: Option<String>,
        saved: Option<PathBuf>,
        title: String,
        detail: String,
    },
    Note {
        title: String,
        body: String,
        color: Option<Color>,
        glyph: char,
        error: bool,
    },
}

pub struct Toast {
    pub window: Option<Window>,
    body: Option<Body>,
    remaining: f32,
    duration: f32,
    leaving: bool,
    landed: bool,
    last_tick: Instant,
}

struct Layout {
    width: f32,
    height: f32,
    thumbnail_area: Rect,
    thumbnail: Rect,
}

fn layout(body: &Body) -> Layout {
    const MIN_AREA_HEIGHT: f32 = 64.0;
    const NOTE_HEIGHT: f32 = 48.0;
    const NOTE_HEIGHT_TWO_LINES: f32 = 64.0;
    match body {
        Body::Snip { image, .. } => {
            let area_width = WIDTH - 2.0 * PADDING;
            let aspect = image.width as f32 / image.height.max(1) as f32;
            let mut thumbnail_width = area_width;
            let mut thumbnail_height = thumbnail_width / aspect;
            if thumbnail_height > THUMBNAIL_MAX_HEIGHT {
                thumbnail_height = THUMBNAIL_MAX_HEIGHT;
                thumbnail_width = thumbnail_height * aspect;
            }
            let area_height = thumbnail_height.max(MIN_AREA_HEIGHT).round();
            let area = rect_at(PADDING, PADDING, area_width, area_height);
            let thumbnail = Rect::centered(area.center(), thumbnail_width, thumbnail_height);
            let text_height = PADDING + theme::BODY_LINE + theme::CAPTION_LINE + BUTTONS_GAP;
            Layout {
                width: WIDTH,
                height: PADDING + area_height + text_height + BUTTON_HEIGHT + PADDING,
                thumbnail_area: area,
                thumbnail,
            }
        }
        Body::Note { body, .. } => {
            let height = if body.is_empty() { NOTE_HEIGHT } else { NOTE_HEIGHT_TWO_LINES };
            Layout { width: WIDTH, height, thumbnail_area: Rect::default(), thumbnail: Rect::default() }
        }
    }
}

fn monitor_for(area: &RECT) -> Monitor {
    let monitors = capture::monitors();
    let (center_x, center_y) = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
    capture::monitor_at(&monitors, center_x, center_y).cloned().unwrap_or(Monitor {
        rect: *area,
        work: *area,
        scale: 1.0,
        primary: true,
    })
}

fn card_origin(corner: Corner, monitor: &Monitor, width: f32, height: f32) -> (f32, f32) {
    let scale = monitor.scale;
    let work = &monitor.work;
    let (cw, ch) = (width * scale, height * scale);
    let gap = GAP * scale;
    let x = match corner {
        Corner::BottomRight | Corner::TopRight => work.right as f32 - gap - cw,
        _ => work.left as f32 + gap,
    };
    let y = match corner {
        Corner::BottomRight | Corner::BottomLeft => work.bottom as f32 - gap - ch,
        _ => work.top as f32 + gap,
    };
    (x.round(), y.round())
}

pub fn thumbnail_target(context: &Context, selection: &RECT, width: u32, height: u32) -> Option<Rect> {
    let monitor = monitor_for(selection);
    let sizes = layout(&Body::Snip {
        image: Arc::new(Image { width, height, pixels: Vec::new() }),
        texture: None,
        info: SnipInfo::default(),
        key: String::new(),
        id: None,
        saved: None,
        title: String::new(),
        detail: String::new(),
    });
    let (x, y) = card_origin(context.settings.preview_corner, &monitor, sizes.width, sizes.height);
    let scale = monitor.scale;
    Some(rect(
        x + sizes.thumbnail.x0 * scale,
        y + sizes.thumbnail.y0 * scale,
        x + sizes.thumbnail.x1 * scale,
        y + sizes.thumbnail.y1 * scale,
    ))
}

impl Toast {
    pub fn new() -> Toast {
        Toast {
            window: None,
            body: None,
            remaining: 0.0,
            duration: 6.0,
            leaving: false,
            landed: false,
            last_tick: Instant::now(),
        }
    }

    pub fn visible(&self) -> bool {
        self.window.as_ref().is_some_and(|window| window.visible)
    }

    pub fn snip_id(&self) -> Option<&str> {
        match &self.body {
            Some(Body::Snip { id, .. }) => id.as_deref(),
            _ => None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_snip(
        &mut self,
        context: &mut Context,
        image: Arc<Image>,
        info: SnipInfo,
        key: String,
        id: Option<String>,
        near: &RECT,
        landed: bool,
    ) {
        let graphics = graphics();
        let texture = Texture::from_pixels(
            &graphics,
            image.width,
            image.height,
            &image.pixels,
            image.width * BYTES_PER_PIXEL as u32,
            true,
        )
        .ok();
        let detail = format!("{} \u{00D7} {}", image.width, image.height);
        let body =
            Body::Snip { image, texture, info, key, id, saved: None, title: "Copied to clipboard".into(), detail };
        self.present(context, body, near, landed);
    }

    pub fn note(&mut self, context: &mut Context, title: &str, body: &str, color: Option<Color>, error: bool) {
        let near = capture::cursor_position();
        let spot = RECT { left: near.x, top: near.y, right: near.x + 1, bottom: near.y + 1 };
        let glyph = if error { icon::ERROR } else { icon::SUCCESS };
        let note = Body::Note { title: title.into(), body: body.into(), color, glyph, error };
        self.present(context, note, &spot, false);
    }

    pub fn update_snip(&mut self, key: &str, title: Option<String>, detail: Option<String>, saved: Option<PathBuf>) {
        if let Some(Body::Snip {
            key: shown_key, title: shown_title, detail: shown_detail, saved: shown_saved, ..
        }) = &mut self.body
        {
            if shown_key == key {
                if let Some(text) = title {
                    *shown_title = text;
                }
                if let Some(text) = detail {
                    *shown_detail = text;
                }
                if saved.is_some() {
                    *shown_saved = saved;
                }
                if let Some(window) = self.window.as_mut() {
                    window.dirty = true;
                }
            }
        }
    }

    fn present(&mut self, context: &mut Context, body: Body, near: &RECT, landed: bool) {
        let sizes = layout(&body);
        let monitor = monitor_for(near);
        let scale = monitor.scale;
        let (center_x, center_y) = card_origin(context.settings.preview_corner, &monitor, sizes.width, sizes.height);
        let margin = MARGIN * scale;
        let bounds = RECT {
            left: (center_x - margin) as i32,
            top: (center_y - margin) as i32,
            right: (center_x + sizes.width * scale + margin).ceil() as i32,
            bottom: (center_y + sizes.height * scale + margin).ceil() as i32,
        };
        if self.window.is_none() {
            let options = WindowOptions {
                title: "RustSnip".into(),
                style: Style::Card,
                rect: bounds,
                topmost: true,
                min_dips: (0.0, 0.0),
                exclude_from_capture: true,
            };
            match Window::new(options) {
                Ok(window) => self.window = Some(window),
                Err(error) => {
                    crate::system::log(&format!("preview window failed: {error}"));
                    return;
                }
            }
        }
        let was_visible = self.visible();
        let window = self.window.as_mut().unwrap();
        window.set_rect(bounds);
        window.scale = scale;
        if !was_visible {
            window.ui = UiState::default();
        }
        self.body = Some(body);
        self.duration =
            if matches!(self.body, Some(Body::Note { .. })) { NOTE_SECONDS } else { context.settings.preview_seconds };
        self.remaining = self.duration;
        self.leaving = false;
        self.landed = landed;
        self.last_tick = Instant::now();
        let window = self.window.as_mut().unwrap();
        window.frozen_backdrop = !context.settings.glass_live;
        window.refresh_backdrop(true, Duration::ZERO);
        self.render(context);
        let window = self.window.as_mut().unwrap();
        window.raise(true);
        window.show(false);
    }

    pub fn dismiss(&mut self) {
        self.leaving = true;
        if let Some(window) = self.window.as_mut() {
            window.dirty = true;
        }
    }

    pub fn needs_frame(&self, now: Instant) -> bool {
        self.window.as_ref().is_some_and(|window| window.needs_frame(now))
    }

    pub fn next_wake(&self) -> Option<Instant> {
        self.window.as_ref().and_then(|window| window.next_wake())
    }

    pub fn tick(&mut self, context: &mut Context) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_tick).as_secs_f32().min(MAX_FRAME_SECONDS);
        self.last_tick = now;
        let Some(window) = self.window.as_mut() else { return };
        if !window.visible {
            return;
        }
        let hovered = window.input.inside;
        if !self.leaving && !hovered {
            self.remaining -= elapsed;
            if self.remaining <= 0.0 {
                self.leaving = true;
            }
        }
        if !self.leaving {
            window.refresh_backdrop(false, context.settings.glass_refresh());
        }
        if window.needs_frame(now) || !self.leaving {
            self.render(context);
        }
    }

    fn render(&mut self, context: &mut Context) {
        const SHORTEST_DURATION: f32 = 0.1;
        let theme = context.theme.clone();
        let Some(window) = self.window.as_mut() else { return };
        let Some(body) = self.body.as_mut() else { return };
        let state = (self.remaining / self.duration.max(SHORTEST_DURATION), self.leaving, self.landed);
        let mut done = false;
        let mut close = false;
        window.frame(&theme, |ui| {
            let (is_done, wants_close) = draw(ui, body, state, context);
            done = is_done;
            close = wants_close;
        });
        if close {
            self.leaving = true;
            window.dirty = true;
        }
        if done && self.leaving {
            window.clear();
            window.hide();
            self.body = None;
        }
    }
}

/// returns (gone, wants to close)
fn draw(
    ui: &mut Ui,
    body: &mut Body,
    (left, leaving, landed): (f32, bool, bool),
    context: &mut Context,
) -> (bool, bool) {
    const LEAVE_SLIDE: f32 = 36.0;
    const ARRIVE_SLIDE: f32 = 18.0;
    const POP_FROM: f32 = 0.96;
    const RADIUS: f32 = 10.0;
    let theme = ui.theme;
    let sizes = layout(body);
    let appear = ui.spring_from(id("appear"), 0, 0.0, if leaving { 0.0 } else { 1.0 }, speed::SMOOTH);
    if leaving && appear < VISIBLE {
        return (true, false);
    }
    let slide = if leaving {
        point((1.0 - appear) * LEAVE_SLIDE, 0.0)
    } else {
        point(0.0, (1.0 - appear) * if landed { 0.0 } else { ARRIVE_SLIDE })
    };
    let card = rect_at(MARGIN, MARGIN, sizes.width, sizes.height).offset(slide);
    let pop = if landed { 1.0 } else { lerp(POP_FROM, 1.0, ease_out_back(appear)) };
    let card = Rect::centered(card.center(), card.width() * pop, card.height() * pop);
    let alpha = appear;
    ui.block(id("card"), card);
    ui.painter.glass(card, RADIUS, &theme.popup, alpha);
    // the shadow margin lets clicks through
    ui.see_through(rect(0.0, 0.0, ui.painter.width(), card.y0));
    let offset = card.min();
    let area = sizes.thumbnail_area.offset(offset);
    let mut close = match body {
        Body::Snip { .. } => draw_snip(ui, context, body, area, sizes.thumbnail.offset(offset), alpha, landed),
        Body::Note { .. } => {
            draw_note(ui, body, card, alpha);
            false
        }
    };
    if close_button(ui, body, card, area, left, leaving, alpha) {
        close = true;
    }
    ui.animate();
    (false, close)
}

fn draw_snip(
    ui: &mut Ui,
    context: &mut Context,
    snip: &Body,
    area: Rect,
    thumbnail: Rect,
    alpha: f32,
    landed: bool,
) -> bool {
    const THUMBNAIL_RADIUS: f32 = 6.0;
    const HOVER_GROW: f32 = 0.025;
    const LANDED_FADE_IN: f32 = 3.0;
    let Body::Snip { image, texture, info, id: snip_id, saved, title, detail, .. } = snip else { return false };
    let theme = ui.theme;
    let mut close = false;
    ui.painter.shape(area, THUMBNAIL_RADIUS, theme.fill, None, None, alpha);
    let response = ui.interact(id("thumbnail"), area);
    let hover = ui.hover_amount(&response);
    if response.hovered {
        ui.set_cursor(Cursor::Hand);
    }
    if let Some(texture) = texture {
        let grow = 1.0 + HOVER_GROW * hover;
        let grown = Rect::centered(thumbnail.center(), thumbnail.width() * grow, thumbnail.height() * grow);
        ui.push_clip(area);
        let options = ImageOptions {
            radius: THUMBNAIL_RADIUS,
            opacity: if landed { 1.0f32.min(alpha * LANDED_FADE_IN) } else { alpha },
            ..Default::default()
        };
        ui.painter.image(texture, grown, rect(0.0, 0.0, texture.width as f32, texture.height as f32), &options);
        ui.pop_clip();
    }
    ui.painter.shape(area, THUMBNAIL_RADIUS, Color::TRANSPARENT, Some((1.0, theme.stroke)), None, alpha);
    if response.clicked {
        match context.settings.thumbnail_click {
            ThumbnailClick::Edit => {
                context.commands.push(Command::OpenEditor { image: image.clone(), id: snip_id.clone() })
            }
            ThumbnailClick::Pin => context.commands.push(Command::Pin { image: image.clone(), at: None }),
            ThumbnailClick::OpenFile => match saved {
                Some(path) => context.commands.push(Command::OpenFile(path.clone())),
                None => context.commands.push(Command::OpenEditor { image: image.clone(), id: snip_id.clone() }),
            },
        }
        close = true;
    }

    let text_y = area.y1 + PADDING;
    ui.painter.text(
        title,
        rect_at(area.x0, text_y, area.width(), theme::BODY_LINE),
        &theme::BODY_STRONG,
        theme.text.alpha(alpha),
    );
    let what = if info.app.is_empty() {
        detail.clone()
    } else {
        format!("{}{}{}", detail, theme::DOT, info.app.trim_end_matches(".exe"))
    };
    ui.painter.text(
        &what,
        rect_at(area.x0, text_y + theme::BODY_LINE, area.width(), theme::CAPTION_LINE),
        &theme::CAPTION,
        theme.text2.alpha(alpha),
    );
    let buttons_y = text_y + theme::BODY_LINE + theme::CAPTION_LINE + BUTTONS_GAP;
    if let Some(goes) = snip_buttons(ui, context, snip, area, buttons_y) {
        close = goes;
    }
    close
}

fn snip_buttons(ui: &mut Ui, context: &mut Context, snip: &Body, area: Rect, buttons_y: f32) -> Option<bool> {
    let Body::Snip { image, info, id: snip_id, saved, .. } = snip else { return None };
    let mut buttons: Vec<(char, &str, SnipButton)> = vec![
        (icon::EDIT, "Edit", SnipButton::Edit),
        (icon::PIN, "Pin to screen", SnipButton::Pin),
        (icon::TEXT, "Copy text", SnipButton::CopyText),
        (icon::SAVE_AS, "Save as", SnipButton::SaveAs),
    ];
    if saved.is_some() {
        buttons.push((icon::FOLDER, "Show in folder", SnipButton::ShowInFolder));
    }
    if snip_id.is_some() {
        buttons.push((icon::DELETE, "Delete this snip", SnipButton::Delete));
    }
    let button_width = area.width() / buttons.len() as f32;
    let mut close = None;
    for (i, (glyph, tip, action)) in buttons.into_iter().enumerate() {
        let button = rect_at(area.x0 + button_width * i as f32, buttons_y, button_width, BUTTON_HEIGHT);
        if widgets::icon_button(ui, sub(id("button"), action as u8), button, glyph, tip).clicked {
            match action {
                SnipButton::Edit => {
                    context.commands.push(Command::OpenEditor { image: image.clone(), id: snip_id.clone() })
                }
                SnipButton::Pin => context.commands.push(Command::Pin { image: image.clone(), at: None }),
                SnipButton::CopyText => {
                    context.commands.push(Command::Ocr { image: image.clone(), id: snip_id.clone() })
                }
                SnipButton::SaveAs => {
                    context.commands.push(Command::SaveAs { image: image.clone(), info: info.clone() })
                }
                SnipButton::ShowInFolder => {
                    if let Some(path) = saved {
                        context.commands.push(Command::ShowInFolder(path.clone()));
                    }
                }
                SnipButton::Delete => {
                    if let Some(snip) = snip_id {
                        context.commands.push(Command::Delete(vec![snip.clone()]));
                    }
                }
            }
            close = Some(!matches!(action, SnipButton::CopyText | SnipButton::SaveAs));
        }
    }
    close
}

fn draw_note(ui: &mut Ui, note: &Body, card: Rect, alpha: f32) {
    const SWATCH: f32 = 24.0;
    const SWATCH_RADIUS: f32 = 6.0;
    const GLYPH_SIZE: f32 = 20.0;
    const CLOSE_GAP: f32 = 12.0;
    let Body::Note { title, body, color, glyph, error } = note else { return };
    let theme = ui.theme;
    let center = point(card.x0 + NOTE_GLYPH_X, card.center().y);
    match color {
        Some(color) => {
            let swatch = Rect::centered(center, SWATCH, SWATCH);
            ui.painter.shape(swatch, SWATCH_RADIUS, *color, Some((1.0, theme.stroke)), None, alpha);
        }
        None => {
            let tint = if *error { theme.danger } else { theme.success };
            ui.painter.icon(*glyph, center, GLYPH_SIZE, tint.alpha(alpha));
        }
    }
    let x = card.x0 + NOTE_TEXT_X;
    let width = card.x1 - PADDING - CLOSE_DIAMETER - CLOSE_GAP - x;
    if body.is_empty() {
        ui.painter.text(title, rect_at(x, card.y0, width, card.height()), &theme::BODY_STRONG, theme.text.alpha(alpha));
    } else {
        let top = card.center().y - (theme::BODY_LINE + theme::CAPTION_LINE) * 0.5;
        ui.painter.text(title, rect_at(x, top, width, theme::BODY_LINE), &theme::BODY_STRONG, theme.text.alpha(alpha));
        ui.painter.text(
            body,
            rect_at(x, top + theme::BODY_LINE, width, theme::CAPTION_LINE),
            &theme::CAPTION,
            theme.text2.alpha(alpha),
        );
    }
}

fn close_button(ui: &mut Ui, body: &Body, card: Rect, area: Rect, left: f32, leaving: bool, alpha: f32) -> bool {
    const CORNER_INSET: f32 = 6.0;
    const BACKING_ALPHA: f32 = 0.72;
    const HOVER_ALPHA: f32 = 0.9;
    const GLYPH_SIZE: f32 = 10.0;
    const RING_BELOW: f32 = 0.999;
    const RING_RADIUS: f32 = 14.0;
    const RING_ALPHA: f32 = 0.9;
    let theme = ui.theme;
    let close_center = match body {
        Body::Snip { .. } => {
            point(area.x1 - CORNER_INSET - CLOSE_DIAMETER * 0.5, area.y0 + CORNER_INSET + CLOSE_DIAMETER * 0.5)
        }
        Body::Note { .. } => point(card.x1 - PADDING - CLOSE_DIAMETER * 0.5, card.center().y),
    };
    let close_rect = Rect::centered(close_center, CLOSE_DIAMETER, CLOSE_DIAMETER);
    let response = ui.interact(id("close"), close_rect);
    let hover = ui.hover_amount(&response);
    let glass_background =
        if matches!(body, Body::Snip { .. }) { theme.solid.with_alpha(BACKING_ALPHA) } else { Color::TRANSPARENT };
    ui.painter.shape(
        close_rect,
        CLOSE_DIAMETER * 0.5,
        glass_background.lerp(theme.fill_hover.with_alpha(HOVER_ALPHA), hover),
        None,
        None,
        alpha,
    );
    ui.painter.icon(icon::CLOSE, close_center, GLYPH_SIZE, theme.text.alpha(alpha));
    if !leaving && left < RING_BELOW {
        widgets::ring(ui, close_center, RING_RADIUS, left, 2.0, theme.accent.alpha(alpha * RING_ALPHA));
    }
    response.clicked
}
