use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::app::{Command, Context};
use crate::capture::{self, cursor_position};
use crate::export::SnipInfo;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::{ImageOptions, Shadow};
use crate::graphics::texture::Texture;
use crate::image::{Image, BYTES_PER_PIXEL};
use crate::ui::animation::{ease_out_back, speed, VISIBLE};
use crate::ui::theme::Theme;
use crate::ui::widgets::{self, icon};
use crate::ui::{id, Cursor, Response, Ui};
use crate::window::{Event, Style, Window, WindowOptions};

const MARGIN: f32 = 18.0;
const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 8.0;
const WHEEL_ZOOM_STEP: f32 = 1.1;
const OPACITY_STEP: f32 = 0.05;
const MIN_OPACITY: f32 = 0.15;
const CLOSE_SECONDS: f32 = 0.3;

pub struct Pin {
    pub window: Window,
    pub image: Arc<Image>,
    texture: Texture,
    zoom: f32,
    opacity: f32,
    drag: Option<(POINT, RECT)>,
    moved: bool,
    born: Instant,
    pub closing: Option<Instant>,
    lifted: bool,
}

#[derive(Default)]
struct Requests {
    wheel: f32,
    ctrl: bool,
    close: bool,
    menu: bool,
    copy: bool,
    start_drag: bool,
    released: bool,
}

/// taken out, the window is busy drawing
struct Look<'a> {
    texture: &'a Texture,
    opacity: f32,
    shadow: bool,
    lifted: bool,
    born: Instant,
    closing: Option<Instant>,
}

fn window_rect(center: (f32, f32), image: &Image, zoom: f32, scale: f32) -> RECT {
    let width = image.width as f32 * zoom + 2.0 * MARGIN * scale;
    let height = image.height as f32 * zoom + 2.0 * MARGIN * scale;
    RECT {
        left: (center.0 - width * 0.5).round() as i32,
        top: (center.1 - height * 0.5).round() as i32,
        right: (center.0 + width * 0.5).round() as i32,
        bottom: (center.1 + height * 0.5).round() as i32,
    }
}

impl Pin {
    pub fn new(context: &mut Context, image: Arc<Image>, at: Option<RECT>) -> Option<Pin> {
        const MAX_WORK_SHARE: f32 = 0.9;
        let monitors = capture::monitors();
        let cursor = cursor_position();
        let anchor =
            at.map(|area| ((area.left + area.right) / 2, (area.top + area.bottom) / 2)).unwrap_or((cursor.x, cursor.y));
        let monitor = capture::monitor_at(&monitors, anchor.0, anchor.1)?;
        let scale = monitor.scale;
        let fit = ((monitor.work.right - monitor.work.left) as f32 * MAX_WORK_SHARE / image.width as f32)
            .min((monitor.work.bottom - monitor.work.top) as f32 * MAX_WORK_SHARE / image.height as f32);
        let zoom = fit.min(1.0);
        let bounds = window_rect((anchor.0 as f32, anchor.1 as f32), &image, zoom, scale);
        let options = WindowOptions {
            title: "RustSnip pin".into(),
            style: Style::Tool,
            rect: bounds,
            topmost: true,
            min_dips: (0.0, 0.0),
            exclude_from_capture: context.settings.exclude_from_capture,
        };
        let window = Window::new(options).ok()?;
        let texture = Texture::from_pixels(
            &graphics(),
            image.width,
            image.height,
            &image.pixels,
            image.width * BYTES_PER_PIXEL as u32,
            true,
        )
        .ok()?;
        let mut pin = Pin {
            window,
            image,
            texture,
            zoom,
            opacity: context.settings.pin_opacity,
            drag: None,
            moved: false,
            born: Instant::now(),
            closing: None,
            lifted: at.is_some(),
        };
        pin.window.raise(true);
        pin.render(context);
        pin.window.show(true);
        Some(pin)
    }

    pub fn handle(&mut self, event: &Event) {
        self.window.handle(event);
    }

    fn set_zoom(&mut self, zoom: f32, around: POINT) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let bounds = self.window.screen_rect();
        let scale = self.window.scale;
        let margin = MARGIN * scale;
        let fraction_x =
            ((around.x - bounds.left) as f32 - margin) / ((bounds.right - bounds.left) as f32 - 2.0 * margin);
        let fraction_y =
            ((around.y - bounds.top) as f32 - margin) / ((bounds.bottom - bounds.top) as f32 - 2.0 * margin);
        let width = self.image.width as f32 * zoom;
        let height = self.image.height as f32 * zoom;
        let left = around.x as f32 - margin - fraction_x * width;
        let top = around.y as f32 - margin - fraction_y * height;
        self.zoom = zoom;
        self.window.set_rect(RECT {
            left: left as i32,
            top: top as i32,
            right: (left + width + 2.0 * margin) as i32,
            bottom: (top + height + 2.0 * margin) as i32,
        });
    }

    pub fn render(&mut self, context: &mut Context) {
        let theme = context.theme.clone();
        let look = Look {
            texture: &self.texture,
            opacity: self.opacity,
            shadow: context.settings.pin_shadow,
            lifted: self.lifted,
            born: self.born,
            closing: self.closing,
        };
        let mut requests = Requests::default();
        self.window.frame(&theme, |ui| {
            let (popped, response) = draw_picture(ui, &theme, &look);
            action_bar(ui, popped, &response, &mut requests);
            read_input(ui, popped, &response, &mut requests);
        });

        self.follow_drag(&requests);
        self.apply_wheel(requests.wheel, requests.ctrl);
        if requests.copy {
            context.commands.push(Command::Copy { image: self.image.clone(), note: true });
        }
        if requests.menu {
            let cursor = cursor_position();
            context.commands.push(Command::PinMenu { hwnd: self.window.hwnd, at: cursor });
        }
        if requests.close && self.closing.is_none() {
            self.closing = Some(Instant::now());
            self.window.dirty = true;
        }
    }

    fn follow_drag(&mut self, requests: &Requests) {
        if requests.start_drag {
            self.drag = Some((cursor_position(), self.window.screen_rect()));
            self.moved = false;
        }
        if let Some((from, start)) = self.drag {
            let now = cursor_position();
            let (moved_x, moved_y) = (now.x - from.x, now.y - from.y);
            if moved_x.abs() + moved_y.abs() > 2 {
                self.moved = true;
            }
            if self.moved {
                self.window.move_to(start.left + moved_x, start.top + moved_y);
            }
            if requests.released || !self.window.input.down[0] {
                self.drag = None;
            } else {
                self.window.dirty = true;
            }
        }
    }

    fn apply_wheel(&mut self, wheel: f32, ctrl: bool) {
        if wheel == 0.0 {
            return;
        }
        if ctrl {
            self.opacity = (self.opacity + wheel * OPACITY_STEP).clamp(MIN_OPACITY, 1.0);
        } else {
            let zoom = self.zoom * WHEEL_ZOOM_STEP.powf(wheel);
            self.set_zoom(zoom, cursor_position());
        }
        self.window.dirty = true;
    }

    /// in menu order
    pub fn menu_commands(&self) -> Vec<(crate::ui::widgets::MenuItem, Command)> {
        use crate::ui::widgets::MenuItem;
        let image = self.image.clone();
        vec![
            (
                MenuItem::new("Copy").glyph(icon::COPY).hint("Ctrl+C"),
                Command::Copy { image: image.clone(), note: true },
            ),
            (MenuItem::new("Edit").glyph(icon::EDIT), Command::OpenEditor { image: image.clone(), id: None }),
            (MenuItem::new("Copy text").glyph(icon::TEXT), Command::Ocr { image: image.clone(), id: None }),
            (
                MenuItem::new("Save as").glyph(icon::SAVE_AS),
                Command::SaveAs {
                    image: image.clone(),
                    info: SnipInfo {
                        width: image.width,
                        height: image.height,
                        time: crate::system::LocalTime::now(),
                        ..Default::default()
                    },
                },
            ),
            (MenuItem::new("Actual size").glyph(icon::ZOOM_IN).separator(), Command::PinActualSize(self.window.hwnd)),
            (MenuItem::new("Close").glyph(icon::CLOSE).hint("Esc").separator(), Command::ClosePin(self.window.hwnd)),
        ]
    }

    pub fn actual_size(&mut self) {
        let bounds = self.window.screen_rect();
        self.set_zoom(1.0, POINT { x: (bounds.left + bounds.right) / 2, y: (bounds.top + bounds.bottom) / 2 });
    }

    pub fn closed(&self) -> bool {
        self.closing.is_some_and(|since| since.elapsed().as_secs_f32() > CLOSE_SECONDS)
    }
}

fn draw_picture(ui: &mut Ui, theme: &Theme, look: &Look) -> (Rect, Response) {
    const POP_FROM: f32 = 0.94;
    const LIFT_SPEED: f32 = 6.0;
    const RADIUS: f32 = 6.0;
    const SHADOW_OPACITY: f32 = 0.42;
    const SHADOW_OFFSET: f32 = 4.0;
    const SHADOW_LIFT: f32 = 3.0;
    const SHADOW_SOFTNESS: f32 = 16.0;
    const HOVER_EDGE_ALPHA: f32 = 0.9;
    const EDGE_ALPHA: f32 = 0.18;
    let bounds = ui.painter.bounds();
    let card = bounds.shrink(MARGIN);
    let age = look.born.elapsed().as_secs_f32();
    let appear = if look.closing.is_some() {
        ui.spring(id("appear"), 0, 0.0, speed::QUICK)
    } else {
        ui.spring_from(id("appear"), 0, 0.0, 1.0, speed::SMOOTH)
    };
    let pop = if look.lifted { 1.0 } else { lerp(POP_FROM, 1.0, ease_out_back(appear)) };
    let popped = Rect::centered(card.center(), card.width() * pop, card.height() * pop);
    let response = ui.interact(id("pin"), popped);
    let hover = ui.hover_amount(&response);
    if look.shadow {
        let lift = if look.lifted { (age * LIFT_SPEED).min(1.0) } else { appear };
        ui.painter.shape(
            popped,
            RADIUS,
            Color::TRANSPARENT,
            None,
            Some(Shadow::new(SHADOW_OPACITY * lift, SHADOW_OFFSET + SHADOW_LIFT * lift, SHADOW_SOFTNESS)),
            look.opacity * appear,
        );
    }
    let options = ImageOptions {
        radius: RADIUS,
        opacity: look.opacity * if look.lifted && look.closing.is_none() { 1.0 } else { appear },
        ..Default::default()
    };
    let texture = look.texture;
    ui.painter.image(texture, popped, rect(0.0, 0.0, texture.width as f32, texture.height as f32), &options);
    ui.painter.shape(
        popped,
        RADIUS,
        Color::TRANSPARENT,
        Some((1.0, theme.accent.alpha(HOVER_EDGE_ALPHA * hover).lerp(Color::WHITE.alpha(EDGE_ALPHA), 1.0 - hover))),
        None,
        appear,
    );
    (popped, response)
}

fn action_bar(ui: &mut Ui, popped: Rect, response: &Response, requests: &mut Requests) {
    const MIN_WIDTH: f32 = 110.0;
    const MIN_HEIGHT: f32 = 48.0;
    const INSET: f32 = 6.0;
    let bar_shown =
        ui.spring(id("bar"), 0, if response.hovered || ui.mouse_in(popped) { 1.0 } else { 0.0 }, speed::QUICK);
    if bar_shown > VISIBLE && popped.width() > MIN_WIDTH && popped.height() > MIN_HEIGHT {
        let buttons =
            [(icon::COPY, "Copy (Ctrl+C)", None), (icon::MORE, "More", None), (icon::CLOSE, "Close (Esc)", None)];
        match widgets::button_pill(ui, id("bar"), point(popped.x1 - INSET, popped.y0 + INSET), &buttons, bar_shown) {
            Some(0) => requests.copy = true,
            Some(1) => requests.menu = true,
            Some(_) => requests.close = true,
            None => {}
        }
    }
}

fn read_input(ui: &mut Ui, popped: Rect, response: &Response, requests: &mut Requests) {
    if response.hovered {
        ui.set_cursor(Cursor::Move);
    }
    if response.pressed {
        requests.start_drag = true;
        if response.double_clicked {
            requests.close = true;
        }
    }
    if ui.input.released[0] {
        requests.released = true;
    }
    if response.right_clicked {
        requests.menu = true;
    }
    if ui.mouse_in(popped) {
        requests.wheel = ui.input.wheel;
        requests.ctrl = ui.input.modifiers.ctrl;
    }
    for key in &ui.input.keys {
        match VIRTUAL_KEY(key.virtual_key) {
            VK_ESCAPE => requests.close = true,
            _ if key.modifiers.ctrl && key.virtual_key == b'C' as u16 => requests.copy = true,
            _ => {}
        }
    }
}
