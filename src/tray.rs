use std::time::Duration;

use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{Command, Context};
use crate::capture;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::Painter;
use crate::graphics::texture::Texture;
use crate::system::log;
use crate::ui::animation::speed;
use crate::ui::widgets::{
    self, icon, MenuItem, MENU_GLYPH_CENTER, MENU_HINT_GAP, MENU_LINE_INSET, MENU_PADDING, MENU_RADIUS, MENU_SLIDE,
    MENU_TEXT_AFTER_GLYPH, MENU_TEXT_INSET,
};
use crate::ui::{id, theme, Ui};
use crate::window::{Event, Style, Window, WindowOptions};

pub const WM_TRAY: u32 = WM_APP + 5;
const TRAY_ID: u32 = 1;
const MARGIN: f32 = 24.0;
const WIDTH: f32 = 272.0;
const HEADER_HEIGHT: f32 = 48.0;

fn draw_tile(painter: &mut Painter, tile: Rect, accent: Color, alpha: f32) {
    const RADIUS_SHARE: f32 = 0.26;
    const GLYPH_SHARE: f32 = 0.62;
    const SIDE_PER_BORDER_PIXEL: f32 = 24.0;
    const MAX_BORDER: f32 = 2.0;
    const BORDER_ALPHA: f32 = 0.22;
    painter.shape(
        tile,
        tile.width() * RADIUS_SHARE,
        accent,
        Some(((tile.width() / SIDE_PER_BORDER_PIXEL).min(MAX_BORDER), Color::WHITE.alpha(BORDER_ALPHA))),
        None,
        alpha,
    );
    painter.icon(icon::CLIPPING, tile.center(), tile.width() * GLYPH_SHARE, Color::WHITE.alpha(alpha));
}

pub fn app_icon(size: i32) -> Option<HICON> {
    const SIDE_PER_INSET_PIXEL: f32 = 16.0;
    let graphics = graphics();
    let texture = Texture::new(&graphics, size as u32, size as u32, false, true).ok()?;
    let mut painter = Painter::new(&graphics, texture.target(&graphics).ok()?, 1.0);
    painter.clear(Color::TRANSPARENT);
    let side = size as f32;
    let inset = (side / SIDE_PER_INSET_PIXEL).floor();
    draw_tile(&mut painter, rect(inset, inset, side - inset, side - inset), theme::system_accent(), 1.0);
    painter.finish();
    let pixels = texture.read(&graphics).ok()?;
    unsafe { crate::window::icon_from_pixels(size, &pixels, None) }
}

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    shown: bool,
    /// explorer sends this after it restarts
    pub created_message: u32,
}

impl Tray {
    pub fn new(hwnd: HWND) -> Tray {
        let created_message = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) };
        Tray { hwnd, icon: app_icon(size).unwrap_or_default(), shown: false, created_message }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: TRAY_ID,
            ..Default::default()
        }
    }

    pub fn show(&mut self, tip: &str) {
        let mut data = self.data();
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = WM_TRAY;
        data.hIcon = self.icon;
        let room = data.szTip.len() - 1;
        for (destination, source) in data.szTip.iter_mut().zip(tip.encode_utf16().take(room)) {
            *destination = source;
        }
        unsafe {
            let ok = Shell_NotifyIconW(if self.shown { NIM_MODIFY } else { NIM_ADD }, &data).as_bool();
            if !ok && !self.shown {
                log("tray icon not added");
                return;
            }
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
        }
        self.shown = true;
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            }
            self.shown = false;
        }
    }

    pub fn restore(&mut self, tip: &str) {
        self.shown = false;
        self.show(tip);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.hide();
        if !self.icon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

pub struct Header {
    pub title: String,
    pub detail: String,
}

/// its own window to reach past its opener
pub struct PopupMenu {
    pub window: Window,
    items: Vec<MenuItem>,
    commands: Vec<Option<Command>>,
    header: Option<Header>,
    below: bool,
    closing: bool,
    pub gone: bool,
}

impl PopupMenu {
    pub fn open(
        context: &mut Context,
        at: POINT,
        header: Option<Header>,
        entries: Vec<(MenuItem, Command)>,
    ) -> Option<PopupMenu> {
        const CURSOR_GAP: f32 = 6.0;
        let monitors = capture::monitors();
        let monitor = capture::monitor_at(&monitors, at.x, at.y)?.clone();
        let scale = monitor.scale;
        let (items, commands): (Vec<MenuItem>, Vec<Option<Command>>) =
            entries.into_iter().map(|(item, command)| (item, Some(command))).unzip();
        let height = widgets::menu_height(&items) + if header.is_some() { HEADER_HEIGHT } else { 0.0 };
        let (width_pixels, height_pixels, margin_pixels, gap) =
            ((WIDTH + 2.0 * MARGIN) * scale, (height + 2.0 * MARGIN) * scale, MARGIN * scale, CURSOR_GAP * scale);
        let work = monitor.work;
        let below = (at.y as f32) < (work.top + work.bottom) as f32 * 0.5;
        let x = (at.x as f32 - margin_pixels)
            .clamp(work.left as f32 - margin_pixels + gap, work.right as f32 - width_pixels + margin_pixels - gap);
        let y =
            if below { at.y as f32 - margin_pixels + gap } else { at.y as f32 - height_pixels + margin_pixels - gap };
        let y =
            y.clamp(work.top as f32 - margin_pixels + gap, work.bottom as f32 - height_pixels + margin_pixels - gap);
        let bounds = RECT {
            left: x as i32,
            top: y as i32,
            right: (x + width_pixels) as i32,
            bottom: (y + height_pixels) as i32,
        };
        let options = WindowOptions {
            title: "RustSnip menu".into(),
            style: Style::Tool,
            rect: bounds,
            topmost: true,
            min_dips: (0.0, 0.0),
            exclude_from_capture: true,
        };
        let mut window = Window::new(options).ok()?;
        // short lived, one look is enough
        window.frozen_backdrop = true;
        window.refresh_backdrop(true, Duration::ZERO);
        let mut menu = PopupMenu { window, items, commands, header, below, closing: false, gone: false };
        menu.render(context);
        menu.window.show(true);
        Some(menu)
    }

    pub fn handle(&mut self, event: &Event) {
        if matches!(event, Event::Focus(false) | Event::Close) {
            self.closing = true;
        }
        self.window.handle(event);
    }

    pub fn close(&mut self) {
        self.closing = true;
        self.window.dirty = true;
    }

    pub fn render(&mut self, context: &mut Context) {
        const FADED: f32 = 0.02;
        if self.gone {
            return;
        }
        let theme = context.theme.clone();
        let closing = self.closing;
        let (items, header, below) = (&self.items, &self.header, self.below);
        let mut picked = None;
        let mut dismiss = false;
        let mut faded = false;
        self.window.frame(&theme, |ui| {
            let appear = ui.spring_from(id("popup"), 0, 0.0, if closing { 0.0 } else { 1.0 }, speed::SNAPPY);
            if closing && appear < FADED {
                faded = true;
                return;
            }
            let card = ui
                .painter
                .bounds()
                .shrink(MARGIN)
                .offset(point(0.0, (1.0 - appear) * if below { -MENU_SLIDE } else { MENU_SLIDE }));
            let glass = theme.popup;
            ui.painter.glass(card, MENU_RADIUS, &glass, appear);
            let mut list = card;
            if let Some(header) = header {
                draw_header(ui, card, header, appear);
                list = rect(card.x0, card.y0 + HEADER_HEIGHT, card.x1, card.y1);
            }
            picked = widgets::menu_list(ui, id("popup-list"), list, items, appear);
            let pressed_outside = ui.input.pressed.iter().any(|pressed| *pressed) && !card.contains(ui.mouse());
            dismiss = pressed_outside || ui.input.key(VK_ESCAPE.0);
        });
        if faded {
            self.window.hide();
            self.gone = true;
            return;
        }
        if let Some(index) = picked {
            if let Some(command) = self.commands.get_mut(index).and_then(|slot| slot.take()) {
                context.commands.push(command);
            }
            self.window.hide();
            self.gone = true;
        } else if dismiss {
            self.close();
        }
    }
}

fn draw_header(ui: &mut Ui, card: Rect, header: &Header, appear: f32) {
    const TILE: f32 = 24.0;
    let theme = ui.theme;
    let row = rect(
        card.x0 + MENU_PADDING,
        card.y0 + MENU_PADDING,
        card.x1 - MENU_PADDING,
        card.y0 + HEADER_HEIGHT - MENU_PADDING,
    );
    let tile = Rect::centered(point(row.x0 + MENU_GLYPH_CENTER, row.center().y), TILE, TILE);
    draw_tile(&mut ui.painter, tile, theme.accent, appear);
    let detail_width = ui.text_size(&header.detail, &theme::CAPTION).x + 1.0;
    let detail = rect(row.x1 - MENU_TEXT_INSET - detail_width, row.y0, row.x1 - MENU_TEXT_INSET, row.y1);
    ui.painter.text(
        &header.title,
        rect(row.x0 + MENU_TEXT_AFTER_GLYPH, row.y0, detail.x0 - MENU_HINT_GAP, row.y1),
        &theme::BODY_STRONG,
        theme.text.alpha(appear),
    );
    ui.painter.text(&header.detail, detail, &theme::CAPTION.right(), theme.text2.alpha(appear));
    ui.painter.fill(
        rect(
            card.x0 + MENU_LINE_INSET,
            card.y0 + HEADER_HEIGHT - 1.0,
            card.x1 - MENU_LINE_INSET,
            card.y0 + HEADER_HEIGHT,
        ),
        theme.divider.alpha(appear),
    );
}
