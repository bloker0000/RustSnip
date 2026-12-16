// one window per monitor, one shared selection
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

use crate::app::{Captured, Command, Context, Follow, Purpose};
use crate::capture::{self, Frozen, Monitor};
use crate::export::SnipInfo;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::{GlassStyle, ImageOptions, Shadow};
use crate::graphics::texture::Texture;
use crate::image::BYTES_PER_PIXEL;
use crate::settings::{FullScreenScope, SnipMode, WindowMethod, DELAYS, MIN_ANIMATION_SPEED};
use crate::system::LocalTime;
use crate::ui::animation::{ease_in_out, ease_out_cubic, speed, RectSpring, Spring, MAX_FRAME_SECONDS, VISIBLE};
use crate::ui::widgets::{self, icon, MenuItem};
use crate::ui::{id, sub, theme, Cursor, Modifiers, Response, Ui, UiState};
use crate::window::{Style, Window, WindowOptions};

const DRAG_THRESHOLD: f32 = 4.0;
const SNAP_DISTANCE: f32 = 8.0;
const CLOSE_SECONDS: f32 = 0.34;
const FADE_SECONDS: f32 = 0.16;
const HANDLE_SIZE: f32 = 9.0;
const DELAY_WIDTH: f32 = 96.0;
const HANDLE_REACH: f32 = 6.0;
const LASSO_STEP: f32 = 1.5;
const MAGNIFIER_GAP: f32 = 26.0;
const BUTTON_SIZE: f32 = 40.0;
const INK: Color = rgba(0.0, 0.0, 0.0, 0.45);
const LINE_ALPHA: f32 = 0.95;
const HIGHLIGHT_REST: f32 = 0.25;
const HANDLE_SHADOW_OPACITY: f32 = 0.3;
const HANDLE_SHADOW_SOFTNESS: f32 = 3.0;
const BAR_HEIGHT: f32 = 48.0;
const BAR_RADIUS: f32 = BAR_HEIGHT * 0.5;
const BAR_PADDING: f32 = 6.0;
const BUTTON_HEIGHT: f32 = BAR_HEIGHT - 2.0 * BAR_PADDING;
const BUTTON_RADIUS: f32 = BUTTON_HEIGHT * 0.5;
const DIVIDER_BEFORE: f32 = 6.0;
const DIVIDER_AFTER: f32 = 7.0;
const GROUP_GAP: f32 = DIVIDER_BEFORE + DIVIDER_AFTER;
const DIVIDER_INSET: f32 = 14.0;
const ACTIONS: [(char, &str, Follow); 5] = [
    (icon::EDIT, "Edit", Follow::Edit),
    (icon::PIN, "Pin to screen", Follow::Pin),
    (icon::TEXT, "Copy text", Follow::Text),
    (icon::SAVE_AS, "Save as", Follow::SaveAs),
    (icon::COPY, "Copy (Enter)", Follow::Default),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Handle {
    Move,
    Top,
    Bottom,
    Right,
    Left,
    TopRight,
    TopLeft,
    BottomRight,
    BottomLeft,
}

impl Handle {
    fn drag(self, original: Rect, delta: Point) -> Rect {
        if let Handle::Move = self {
            return original.offset(delta);
        }
        let mut adjusted = original;
        if matches!(self, Handle::Left | Handle::TopLeft | Handle::BottomLeft) {
            adjusted.x0 += delta.x;
        }
        if matches!(self, Handle::Right | Handle::TopRight | Handle::BottomRight) {
            adjusted.x1 += delta.x;
        }
        if matches!(self, Handle::Top | Handle::TopRight | Handle::TopLeft) {
            adjusted.y0 += delta.y;
        }
        if matches!(self, Handle::Bottom | Handle::BottomRight | Handle::BottomLeft) {
            adjusted.y1 += delta.y;
        }
        adjusted
    }

    fn cursor(self) -> Cursor {
        match self {
            Handle::Move => Cursor::Move,
            Handle::Top | Handle::Bottom => Cursor::ResizeVertical,
            Handle::Right | Handle::Left => Cursor::ResizeHorizontal,
            Handle::TopRight | Handle::BottomLeft => Cursor::ResizeDiagonalUp,
            Handle::TopLeft | Handle::BottomRight => Cursor::ResizeDiagonalDown,
        }
    }
}

struct Drag {
    start: Point,
    now: Point,
    moved: bool,
}

struct Closing {
    start: Instant,
    from: Rect,
    to: Option<Rect>,
    captured: bool,
}

pub struct Screen {
    pub window: Window,
    monitor: Monitor,
}

struct State {
    texture: Option<Rc<Texture>>,
    frozen: Option<Frozen>,
    active: bool,
    purpose: Purpose,
    mode: SnipMode,
    cursor: Point,
    drag: Option<Drag>,
    lasso: Vec<Point>,
    selection: Option<Rect>,
    adjust: Option<(Handle, Point, Rect)>,
    hover: Option<Rect>,
    highlight: RectSpring,
    highlight_alpha: Spring,
    dim: Spring,
    closing: Option<Closing>,
    bar_screen: usize,
    loupe: bool,
    last_tick: Instant,
    changed: bool,
    moving: bool,
}

pub struct Overlay {
    pub screens: Vec<Screen>,
    state: State,
}

#[derive(Clone, Copy)]
struct View {
    origin: Point,
    scale: f32,
    inverse_scale: f32,
    bounds: Rect,
}

impl View {
    fn new(monitor: &Monitor, scale: f32, bounds: Rect) -> View {
        View {
            origin: point(monitor.rect.left as f32, monitor.rect.top as f32),
            scale,
            inverse_scale: 1.0 / scale,
            bounds,
        }
    }

    fn local(self, global_point: Point) -> Point {
        point(
            (global_point.x - self.origin.x) * self.inverse_scale,
            (global_point.y - self.origin.y) * self.inverse_scale,
        )
    }

    fn local_rect(self, global_rect: Rect) -> Rect {
        rect(
            (global_rect.x0 - self.origin.x) * self.inverse_scale,
            (global_rect.y0 - self.origin.y) * self.inverse_scale,
            (global_rect.x1 - self.origin.x) * self.inverse_scale,
            (global_rect.y1 - self.origin.y) * self.inverse_scale,
        )
    }

    /// whole pixels
    fn global(self, local_point: Point) -> Point {
        point(
            (self.origin.x + local_point.x * self.scale).round(),
            (self.origin.y + local_point.y * self.scale).round(),
        )
    }
}

fn float_rect(source: &RECT) -> Rect {
    rect(source.left as f32, source.top as f32, source.right as f32, source.bottom as f32)
}

fn snap_rect(area: Rect) -> Rect {
    rect(area.x0.floor(), area.y0.floor(), area.x1.ceil(), area.y1.ceil())
}

fn to_rect(area: Rect) -> RECT {
    RECT { left: area.x0 as i32, top: area.y0 as i32, right: area.x1 as i32, bottom: area.y1 as i32 }
}

impl Overlay {
    pub fn new() -> Overlay {
        Overlay {
            screens: Vec::new(),
            state: State {
                texture: None,
                frozen: None,
                active: false,
                purpose: Purpose::Snip,
                mode: SnipMode::Rectangle,
                cursor: point(0.0, 0.0),
                drag: None,
                lasso: Vec::new(),
                selection: None,
                adjust: None,
                hover: None,
                highlight: RectSpring::at(rect(0.0, 0.0, 0.0, 0.0)),
                highlight_alpha: Spring::new(0.0),
                dim: Spring::new(0.0),
                closing: None,
                bar_screen: 0,
                loupe: true,
                last_tick: Instant::now(),
                changed: false,
                moving: false,
            },
        }
    }

    pub fn active(&self) -> bool {
        self.state.active
    }

    /// hidden windows stay around for a fast open
    fn ensure_screens(&mut self, monitors: &[Monitor]) {
        let same =
            self.screens.len() == monitors.len()
                && self.screens.iter().zip(monitors).all(|(screen, monitor)| {
                    screen.monitor.rect == monitor.rect && screen.monitor.scale == monitor.scale
                });
        if same {
            return;
        }
        for screen in &mut self.screens {
            screen.window.destroy();
        }
        self.screens.clear();
        for monitor in monitors {
            let options = WindowOptions {
                title: "RustSnip overlay".into(),
                style: Style::Cover,
                rect: monitor.rect,
                topmost: true,
                min_dips: (0.0, 0.0),
                exclude_from_capture: true,
            };
            match Window::new(options) {
                Ok(mut window) => {
                    window.scale = monitor.scale;
                    self.screens.push(Screen { window, monitor: monitor.clone() })
                }
                Err(error) => crate::system::log(&format!("overlay window failed: {error}")),
            }
        }
    }

    pub fn open(&mut self, context: &mut Context, frozen: Frozen, mode: SnipMode, purpose: Purpose) {
        let started = Instant::now();
        let graphics = graphics();
        let image = &frozen.image;
        let reuse = self
            .state
            .texture
            .as_ref()
            .is_some_and(|texture| texture.width == image.width && texture.height == image.height);
        if reuse {
            let texture = self.state.texture.as_ref().unwrap();
            texture.upload(&graphics, &image.pixels, image.width * BYTES_PER_PIXEL as u32);
            texture.build_pyramid(&graphics);
        } else {
            self.state.texture = Texture::from_pixels(
                &graphics,
                image.width,
                image.height,
                &image.pixels,
                image.width * BYTES_PER_PIXEL as u32,
                true,
            )
            .ok()
            .map(Rc::new);
        }
        if self.state.texture.is_none() {
            crate::system::log("overlay texture failed");
            return;
        }
        self.ensure_screens(&frozen.monitors);
        let (cursor_x, cursor_y) = (frozen.cursor.x, frozen.cursor.y);
        let state = &mut self.state;
        state.bar_screen = self
            .screens
            .iter()
            .position(|screen| capture::contains(&screen.monitor.rect, cursor_x, cursor_y))
            .unwrap_or(0);
        state.frozen = Some(frozen);
        state.active = true;
        state.purpose = purpose;
        state.mode = if purpose == Purpose::Color { SnipMode::Rectangle } else { mode };
        state.cursor = point(cursor_x as f32, cursor_y as f32);
        state.drag = None;
        state.lasso.clear();
        state.selection = None;
        state.adjust = None;
        state.closing = None;
        state.dim = Spring::new(0.0);
        state.highlight_alpha = Spring::new(0.0);
        state.loupe = context.settings.magnifier || purpose == Purpose::Color;
        state.last_tick = Instant::now();
        state.update_hover(context);
        if let Some(hovered) = state.hover {
            state.highlight = RectSpring::at(hovered);
        }
        for i in 0..self.screens.len() {
            self.screens[i].window.ui = UiState::default();
            self.screens[i].window.input = Default::default();
            self.render_screen(i, context);
        }
        for screen in &mut self.screens {
            screen.window.raise(true);
            screen.window.show(false);
        }
        let bar = self.state.bar_screen;
        if let Some(screen) = self.screens.get_mut(bar) {
            screen.window.show(true);
            crate::hook::set_overlay(Some(screen.window.hwnd));
        }
        crate::system::log(&format!("overlay up in {} ms", started.elapsed().as_millis()));
    }

    pub fn needs_frame(&self, now: Instant) -> bool {
        self.state.active
            && (self.state.closing.is_some()
                || self.state.moving
                || self.screens.iter().any(|screen| screen.window.needs_frame(now)))
    }

    pub fn next_wake(&self) -> Option<Instant> {
        self.screens.iter().filter_map(|screen| screen.window.next_wake()).min()
    }

    fn mark_all(&mut self) {
        for screen in &mut self.screens {
            screen.window.dirty = true;
        }
    }

    pub fn tick(&mut self, context: &mut Context) {
        if !self.state.active {
            return;
        }
        let now = Instant::now();
        self.state.moving = self.state.step(context, now);
        if self.state.moving {
            self.mark_all();
        }
        if let Some(closing) = &self.state.closing {
            let total = CLOSE_SECONDS / context.theme.speed.max(MIN_ANIMATION_SPEED);
            if context.theme.speed <= 0.0 || closing.start.elapsed().as_secs_f32() >= total {
                self.finish_close();
                return;
            }
        }
        // monitors with input first
        for pass in 0..2 {
            for i in 0..self.screens.len() {
                let input = &self.screens[i].window.input;
                let busy = input.inside || input.down.iter().any(|candidate| *candidate);
                if (pass == 0) == busy && self.screens[i].window.needs_frame(now) {
                    self.state.changed = false;
                    self.render_screen(i, context);
                    if self.state.changed {
                        self.mark_all();
                    }
                    if !self.state.active {
                        return;
                    }
                }
            }
        }
    }

    fn render_screen(&mut self, index: usize, context: &mut Context) {
        let theme = context.theme.clone();
        let monitor = self.screens[index].monitor.clone();
        let is_bar = index == self.state.bar_screen;
        let state = &mut self.state;
        let window = &mut self.screens[index].window;
        let scale = window.scale;
        window.frame(&theme, |ui| state.draw(ui, &monitor, scale, is_bar, context));
    }

    fn finish_close(&mut self) {
        for screen in &mut self.screens {
            screen.window.clear();
            screen.window.hide();
        }
        self.state.active = false;
        self.state.closing = None;
        self.state.frozen = None;
        crate::hook::set_overlay(None);
    }

    pub fn key(&mut self, virtual_key: u16, modifiers: Modifiers, context: &mut Context) {
        self.state.key(virtual_key, modifiers, context);
        self.mark_all();
    }

    pub fn trim(&mut self) {
        if !self.state.active {
            self.state.texture = None;
        }
    }
}

impl State {
    fn update_hover(&mut self, context: &Context) {
        let Some(frozen) = &self.frozen else { return };
        let (x, y) = (self.cursor.x as i32, self.cursor.y as i32);
        let monitor = capture::monitor_at(&frozen.monitors, x, y).map(|monitor| float_rect(&monitor.rect));
        let window = || {
            frozen
                .windows
                .iter()
                .find(|candidate| capture::contains(&candidate.rect, x, y))
                .map(|window| float_rect(&window.rect))
        };
        self.hover = match self.mode {
            SnipMode::FullScreen if context.settings.full_screen_scope == FullScreenScope::AllMonitors => {
                Some(float_rect(&capture::virtual_screen()))
            }
            SnipMode::FullScreen => monitor,
            SnipMode::Window => window().or(monitor),
            _ if context.settings.detect_windows && self.purpose != Purpose::Color => window().or(monitor),
            _ => None,
        };
    }

    fn step(&mut self, context: &Context, now: Instant) -> bool {
        let waited = now.duration_since(self.last_tick).as_secs_f32();
        let elapsed = waited.min(if self.moving { MAX_FRAME_SECONDS } else { crate::window::refresh_period() });
        self.last_tick = now;
        let pace = context.theme.speed;
        let step = |spring: &mut Spring, stiffness: f32| {
            if pace <= 0.0 {
                spring.set(spring.target);
            } else {
                spring.step(elapsed, stiffness * pace.sqrt());
            }
        };
        self.dim.target = if self.closing.is_some() { 0.0 } else { context.settings.dim };
        step(&mut self.dim, speed::SMOOTH);
        let target = self.hover.filter(|_| self.drag.is_none() && self.selection.is_none() && self.closing.is_none());
        self.highlight_alpha.target = if target.is_some() { 1.0 } else { 0.0 };
        step(&mut self.highlight_alpha, speed::QUICK);
        if let Some(target) = target {
            if self.highlight_alpha.value < VISIBLE {
                self.highlight.snap(target);
            } else if target != self.highlight.target() {
                self.highlight.slide_to(target);
            }
        }
        self.highlight.step(elapsed, pace.sqrt(), HIGHLIGHT_REST);
        !self.dim.settled() || !self.highlight_alpha.settled() || !self.highlight.settled() || self.closing.is_some()
    }

    fn highlight_rect(&self) -> Rect {
        self.highlight.rect()
    }

    fn close(&mut self, flight: Option<(Rect, Option<Rect>)>) {
        if self.closing.is_some() {
            return;
        }
        crate::hook::set_overlay(None);
        let captured = flight.is_some();
        let (from, to) = flight.unwrap_or((rect(0.0, 0.0, 0.0, 0.0), None));
        self.closing = Some(Closing { start: Instant::now(), from, to, captured });
        self.drag = None;
        self.adjust = None;
        self.changed = true;
    }

    fn set_mode(&mut self, mode: SnipMode, context: &mut Context) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        self.selection = None;
        self.lasso.clear();
        self.update_hover(context);
        if context.settings.remember_mode && context.settings.mode != mode {
            context.settings.mode = mode;
            context.settings_changed = true;
        }
        self.changed = true;
    }

    fn info_for(&self, area: Rect) -> SnipInfo {
        let frozen = self.frozen.as_ref().unwrap();
        let center = area.center();
        let window = frozen
            .windows
            .iter()
            .find(|candidate| capture::contains(&candidate.rect, center.x as i32, center.y as i32))
            .or(frozen.foreground.as_ref());
        SnipInfo {
            time: LocalTime::now(),
            width: area.width() as u32,
            height: area.height() as u32,
            app: window.map(|window| window.app.clone()).unwrap_or_default(),
            title: window.map(|window| window.title.clone()).unwrap_or_default(),
        }
    }

    fn capture(&mut self, picked: Rect, follow: Follow, context: &mut Context) {
        let Some(frozen) = &self.frozen else { return };
        let bounds = rect(
            frozen.origin.x as f32,
            frozen.origin.y as f32,
            (frozen.origin.x + frozen.image.width as i32) as f32,
            (frozen.origin.y + frozen.image.height as i32) as f32,
        );
        let area = snap_rect(picked).intersect(&bounds);
        if area.width() < 1.0 || area.height() < 1.0 {
            return;
        }
        let mut printed = None;
        // only whole windows get printed
        if self.mode == SnipMode::Window && context.settings.window_method == WindowMethod::Content {
            if let Some(window) = frozen.windows.iter().find(|candidate| float_rect(&candidate.rect) == picked) {
                printed = capture::print_window(window);
            }
        }
        let mut image = printed.unwrap_or_else(|| {
            frozen.image.crop(
                area.x0 as i32 - frozen.origin.x,
                area.y0 as i32 - frozen.origin.y,
                area.width() as u32,
                area.height() as u32,
            )
        });
        let lasso = self.mode == SnipMode::Freeform && self.lasso.len() > 2;
        if lasso {
            let points: Vec<Point> =
                self.lasso.iter().map(|vertex| point(vertex.x - area.x0, vertex.y - area.y0)).collect();
            image.mask_polygon(&points);
        }
        let purpose = if follow == Follow::Text { Purpose::Text } else { self.purpose };
        let mut info = self.info_for(area);
        info.width = image.width;
        info.height = image.height;
        let to = if purpose == Purpose::Snip && context.settings.preview && follow == Follow::Default {
            crate::toast::thumbnail_target(context, &to_rect(area), image.width, image.height)
        } else {
            None
        };
        context.last_region = Some(to_rect(area));
        context.commands.push(Command::Captured(Box::new(Captured {
            image: Arc::new(image),
            info,
            screen_rect: to_rect(area),
            mode: self.mode,
            purpose,
            follow,
        })));
        self.close(Some((area, to)));
    }

    fn capture_color(&mut self, context: &mut Context) {
        let Some(frozen) = &self.frozen else { return };
        let pixel = frozen.image.pixel(self.cursor.x as i32 - frozen.origin.x, self.cursor.y as i32 - frozen.origin.y);
        let hex = format!("#{:02X}{:02X}{:02X}", pixel[2], pixel[1], pixel[0]);
        context.commands.push(Command::CopyText(hex.clone()));
        context.commands.push(Command::Notify {
            title: format!("Copied {hex}"),
            body: format!("rgb({}, {}, {})", pixel[2], pixel[1], pixel[0]),
            color: Some(rgb8(pixel[2], pixel[1], pixel[0])),
        });
        self.close(None);
    }

    fn click_target(&self, context: &Context) -> Option<Rect> {
        let frozen = self.frozen.as_ref()?;
        let (x, y) = (self.cursor.x as i32, self.cursor.y as i32);
        let monitor = capture::monitor_at(&frozen.monitors, x, y).map(|monitor| float_rect(&monitor.rect));
        match self.mode {
            SnipMode::FullScreen if context.settings.full_screen_scope == FullScreenScope::AllMonitors => {
                Some(float_rect(&capture::virtual_screen()))
            }
            SnipMode::FullScreen => monitor,
            _ => frozen
                .windows
                .iter()
                .find(|candidate| capture::contains(&candidate.rect, x, y))
                .map(|window| float_rect(&window.rect))
                .or(monitor),
        }
    }

    fn finish_selection(&mut self, area: Rect, context: &mut Context) {
        if context.settings.adjust_before_capture && self.purpose != Purpose::Color {
            self.selection = Some(snap_rect(area));
            self.lasso.clear();
            self.changed = true;
        } else {
            let follow = if self.purpose == Purpose::Text { Follow::Text } else { Follow::Default };
            self.capture(area, follow, context);
        }
    }

    fn snap(&self, position: Point, context: &Context) -> Point {
        if !context.settings.snap_edges {
            return position;
        }
        let Some(frozen) = &self.frozen else { return position };
        let mut best = (SNAP_DISTANCE, position.x, SNAP_DISTANCE, position.y);
        let rects =
            frozen.windows.iter().map(|window| window.rect).chain(frozen.monitors.iter().map(|monitor| monitor.rect));
        for raw in rects {
            let bounds = float_rect(&raw);
            if position.y >= bounds.y0 - SNAP_DISTANCE && position.y <= bounds.y1 + SNAP_DISTANCE {
                for x in [bounds.x0, bounds.x1] {
                    let distance = (position.x - x).abs();
                    if distance < best.0 {
                        best.0 = distance;
                        best.1 = x;
                    }
                }
            }
            if position.x >= bounds.x0 - SNAP_DISTANCE && position.x <= bounds.x1 + SNAP_DISTANCE {
                for y in [bounds.y0, bounds.y1] {
                    let distance = (position.y - y).abs();
                    if distance < best.2 {
                        best.2 = distance;
                        best.3 = y;
                    }
                }
            }
        }
        point(best.1, best.3)
    }

    fn key(&mut self, virtual_key: u16, modifiers: Modifiers, context: &mut Context) {
        const SHIFT_NUDGE: i32 = 10;
        if self.closing.is_some() {
            return;
        }
        let key = VIRTUAL_KEY(virtual_key);
        let nudge = if modifiers.shift { SHIFT_NUDGE } else { 1 };
        match key {
            VK_ESCAPE => {
                if self.drag.is_some() {
                    self.drag = None;
                    self.lasso.clear();
                } else if self.selection.is_some() {
                    self.selection = None;
                } else {
                    self.close(None);
                }
            }
            VK_RETURN => {
                if let Some(selection) = self.selection {
                    self.capture(selection, Follow::Default, context);
                } else if self.purpose == Purpose::Color {
                    self.capture_color(context);
                } else if let Some(target) = self.click_target(context) {
                    let follow = if self.purpose == Purpose::Text { Follow::Text } else { Follow::Default };
                    self.capture(target, follow, context);
                }
            }
            VK_SPACE => {
                if let Some(monitor) = self.frozen.as_ref().and_then(|frozen| {
                    capture::monitor_at(&frozen.monitors, self.cursor.x as i32, self.cursor.y as i32)
                }) {
                    let bounds = float_rect(&monitor.rect);
                    self.capture(bounds, Follow::Default, context);
                }
            }
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN => {
                let (nudge_x, nudge_y) = match key {
                    VK_LEFT => (-nudge, 0),
                    VK_RIGHT => (nudge, 0),
                    VK_UP => (0, -nudge),
                    _ => (0, nudge),
                };
                if let Some(selection) = self.selection.as_mut() {
                    let (nudge_x, nudge_y) = (nudge_x as f32, nudge_y as f32);
                    *selection = if modifiers.ctrl {
                        rect(
                            selection.x0,
                            selection.y0,
                            (selection.x1 + nudge_x).max(selection.x0 + 1.0),
                            (selection.y1 + nudge_y).max(selection.y0 + 1.0),
                        )
                    } else {
                        selection.offset(point(nudge_x, nudge_y))
                    };
                } else {
                    let cursor = capture::cursor_position();
                    unsafe {
                        let _ = SetCursorPos(cursor.x + nudge_x, cursor.y + nudge_y);
                    }
                }
            }
            VK_TAB => {
                let current = SnipMode::ALL.iter().position(|candidate| *candidate == self.mode).unwrap_or(0);
                let count = SnipMode::ALL.len();
                let next = if modifiers.shift { (current + count - 1) % count } else { (current + 1) % count };
                self.set_mode(SnipMode::ALL[next], context);
            }
            _ if (b'1'..=b'4').contains(&(virtual_key as u8)) && virtual_key < 0x80 && !modifiers.ctrl => {
                self.set_mode(SnipMode::ALL[(virtual_key as u8 - b'1') as usize], context);
            }
            _ if virtual_key == b'M' as u16 => self.loupe = !self.loupe,
            _ if virtual_key == b'C' as u16 && !modifiers.ctrl => self.capture_color(context),
            _ if virtual_key == b'A' as u16 && modifiers.ctrl => {
                if let Some(monitor) = self.frozen.as_ref().and_then(|frozen| {
                    capture::monitor_at(&frozen.monitors, self.cursor.x as i32, self.cursor.y as i32)
                }) {
                    let bounds = float_rect(&monitor.rect);
                    self.finish_selection(bounds, context);
                }
            }
            _ if virtual_key == b'C' as u16 && modifiers.ctrl => {
                if let Some(selection) = self.selection {
                    self.capture(selection, Follow::Default, context);
                }
            }
            _ => {}
        }
        self.changed = true;
    }

    fn handle_at(&self, selection: Rect, point: Point, tolerance: f32) -> Option<Handle> {
        let near = |value: f32, edge: f32| (value - edge).abs() <= tolerance;
        let inside_x = point.x >= selection.x0 - tolerance && point.x <= selection.x1 + tolerance;
        let inside_y = point.y >= selection.y0 - tolerance && point.y <= selection.y1 + tolerance;
        let (left, right, top, bottom) = (
            near(point.x, selection.x0),
            near(point.x, selection.x1),
            near(point.y, selection.y0),
            near(point.y, selection.y1),
        );
        match (left && inside_y, right && inside_y, top && inside_x, bottom && inside_x) {
            (true, _, true, _) => Some(Handle::TopLeft),
            (_, true, true, _) => Some(Handle::TopRight),
            (true, _, _, true) => Some(Handle::BottomLeft),
            (_, true, _, true) => Some(Handle::BottomRight),
            (true, ..) => Some(Handle::Left),
            (_, true, ..) => Some(Handle::Right),
            (_, _, true, _) => Some(Handle::Top),
            (.., true) => Some(Handle::Bottom),
            _ if selection.contains(point) => Some(Handle::Move),
            _ => None,
        }
    }

    fn draw(&mut self, ui: &mut Ui, monitor: &Monitor, scale: f32, is_bar: bool, context: &mut Context) {
        let Some(texture) = self.texture.clone() else { return };
        let Some(frozen_origin) = self.frozen.as_ref().map(|frozen| frozen.origin) else { return };
        let theme = ui.theme;
        let view = View::new(monitor, scale, ui.painter.bounds());
        let inverse_scale = view.inverse_scale;
        let work = rect(
            (monitor.work.left - monitor.rect.left) as f32 * inverse_scale,
            (monitor.work.top - monitor.rect.top) as f32 * inverse_scale,
            (monitor.work.right - monitor.rect.left) as f32 * inverse_scale,
            (monitor.work.bottom - monitor.rect.top) as f32 * inverse_scale,
        );
        let input = ui.input;
        let closing = self
            .closing
            .as_ref()
            .map(|closing| closing.start.elapsed().as_secs_f32() * theme.speed.max(MIN_ANIMATION_SPEED));
        let alive = closing.is_none();

        if alive && (input.inside || input.down.iter().any(|candidate| *candidate)) {
            let mouse = view.global(ui.mouse());
            if mouse != self.cursor {
                self.cursor = mouse;
                self.update_hover(context);
                self.changed = true;
            }
        }
        let cursor_here = capture::contains(&monitor.rect, self.cursor.x as i32, self.cursor.y as i32);
        let canvas = ui.interact(id("canvas"), view.bounds);

        let fade = closing.map_or(1.0, |elapsed| 1.0 - ease_out_cubic(elapsed / FADE_SECONDS));
        self.draw_frozen(ui, &texture, monitor, view, frozen_origin, fade);
        if alive
            && self.drag.is_none()
            && self.selection.is_none()
            && self.highlight_alpha.value > VISIBLE
            && self.mode != SnipMode::Freeform
        {
            self.draw_hover(ui, view);
        }
        self.draw_drag(ui, view, context);
        if let (Some(selection), true) = (self.selection, alive) {
            self.draw_selection(ui, view, selection, cursor_here, context);
        }
        if alive
            && context.settings.crosshair
            && cursor_here
            && self.drag.is_none()
            && self.selection.is_none()
            && matches!(self.mode, SnipMode::Rectangle | SnipMode::Freeform)
        {
            self.draw_crosshair(ui, view);
        }
        if let (Some(elapsed), Some(closing)) = (closing, &self.closing) {
            if closing.captured {
                draw_flight(ui, &texture, view, closing, elapsed, frozen_origin);
            }
        }
        if alive && cursor_here && self.loupe && self.selection.is_none() {
            self.draw_loupe(ui, &texture, view.local(self.cursor), view.bounds, context, frozen_origin);
        }
        if is_bar {
            self.toolbar(ui, work, closing, context);
        }
        if alive {
            self.canvas_input(ui, &canvas, view, context);
        }
    }

    fn draw_frozen(
        &self,
        ui: &mut Ui,
        texture: &Texture,
        monitor: &Monitor,
        view: View,
        frozen_origin: POINT,
        fade: f32,
    ) {
        const HOVER_GONE: f32 = 0.001;
        let dim = self.dim.value;
        let mut hole = None;
        if let Some(drag) = &self.drag {
            if drag.moved && self.mode != SnipMode::Freeform {
                hole = Some((view.local_rect(rect_between(drag.start, drag.now)), 0.0, 1.0));
            }
        } else if let Some(selection) = self.selection {
            hole = Some((view.local_rect(selection), 0.0, 1.0));
        } else if self.highlight_alpha.value > HOVER_GONE && self.mode != SnipMode::Freeform {
            hole =
                Some((view.local_rect(self.highlight_rect()), 0.0, lerp(1.0 - dim, 1.0, self.highlight_alpha.value)));
        }
        let source = rect(
            (monitor.rect.left - frozen_origin.x) as f32,
            (monitor.rect.top - frozen_origin.y) as f32,
            (monitor.rect.right - frozen_origin.x) as f32,
            (monitor.rect.bottom - frozen_origin.y) as f32,
        );
        let options = ImageOptions { opaque: true, brightness: 1.0 - dim, hole, opacity: fade, ..Default::default() };
        ui.painter.image(texture, view.bounds, source, &options);
        ui.painter.set_backdrop(texture, point(source.x0, source.y0));
    }

    fn draw_hover(&self, ui: &mut Ui, view: View) {
        let theme = ui.theme;
        let one = view.inverse_scale;
        let area = view.local_rect(self.highlight_rect());
        let alpha = self.highlight_alpha.value;
        let width = (2.0 * view.scale).round() * one;
        ui.painter.shape(
            area.grow(width),
            0.0,
            Color::TRANSPARENT,
            Some((width, theme.accent.alpha(LINE_ALPHA * alpha))),
            None,
            1.0,
        );
    }

    fn draw_drag(&self, ui: &mut Ui, view: View, context: &Context) {
        const LASSO_FILL: f32 = 0.1;
        const LASSO_WIDTH: f32 = 1.5;
        const INK_WIDTH: f32 = 3.0;
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.moved) else { return };
        if self.mode == SnipMode::Freeform {
            let points: Vec<Point> = self.lasso.iter().map(|vertex| view.local(*vertex)).collect();
            if let Some(path) = ui.painter.path(&points, true) {
                if let Ok(geometry) = windows::core::Interface::cast(&path) {
                    ui.painter.geometry(&geometry, Some(Color::WHITE.alpha(LASSO_FILL)), Some((INK_WIDTH, INK)));
                    ui.painter.geometry(&geometry, None, Some((LASSO_WIDTH, Color::WHITE.alpha(LINE_ALPHA))));
                }
            }
        } else {
            outline(ui, view.local_rect(rect_between(drag.start, drag.now)), view.inverse_scale);
        }
        if context.settings.size_label {
            let dragged = rect_between(drag.start, drag.now);
            size_label(
                ui,
                view.local_rect(dragged),
                dragged.width().round() as u32,
                dragged.height().round() as u32,
                view.bounds,
                None,
            );
        }
    }

    fn draw_selection(&mut self, ui: &mut Ui, view: View, selection: Rect, cursor_here: bool, context: &mut Context) {
        let area = view.local_rect(selection);
        outline(ui, area, view.inverse_scale);
        let center = area.center();
        for handle_center in [
            point(area.x0, area.y0),
            point(center.x, area.y0),
            point(area.x1, area.y0),
            point(area.x1, center.y),
            point(area.x1, area.y1),
            point(center.x, area.y1),
            point(area.x0, area.y1),
            point(area.x0, center.y),
        ] {
            let handle_rect = Rect::centered(handle_center, HANDLE_SIZE, HANDLE_SIZE);
            ui.painter.shape(
                handle_rect,
                HANDLE_SIZE * 0.5,
                Color::WHITE,
                Some((1.0, INK)),
                Some(Shadow::new(HANDLE_SHADOW_OPACITY, 1.0, HANDLE_SHADOW_SOFTNESS)),
                1.0,
            );
        }
        let bar =
            (cursor_here || area.intersect(&view.bounds).width() > 0.0).then(|| action_bar_rect(area, view.bounds));
        if context.settings.size_label {
            size_label(ui, area, selection.width() as u32, selection.height() as u32, view.bounds, bar);
        }
        if let Some(bar) = bar {
            self.action_bar(ui, bar, context);
        }
    }

    fn draw_crosshair(&self, ui: &mut Ui, view: View) {
        const HOVER_FADE: f32 = 0.4;
        const BAND_PIXELS: f32 = 3.0;
        const BAND_ALPHA: f32 = 0.22;
        const CROSSHAIR_ALPHA: f32 = 0.62;
        let one = view.inverse_scale;
        let bounds = view.bounds;
        let cursor = view.local(self.cursor);
        let strength = 1.0 - self.highlight_alpha.value * HOVER_FADE;
        let across = |at: f32, width: f32| rect(bounds.x0, at, bounds.x1, at + width);
        let down = |at: f32, width: f32| rect(at, bounds.y0, at + width, bounds.y1);
        for band in [across(cursor.y - one, BAND_PIXELS * one), down(cursor.x - one, BAND_PIXELS * one)] {
            ui.painter.fill(band, Color::BLACK.alpha(BAND_ALPHA * strength));
        }
        for line in [across(cursor.y, one), down(cursor.x, one)] {
            ui.painter.fill(line, Color::WHITE.alpha(CROSSHAIR_ALPHA * strength));
        }
    }

    fn canvas_input(&mut self, ui: &mut Ui, canvas: &Response, view: View, context: &mut Context) {
        let input = ui.input;
        let mouse = view.global(ui.mouse());
        let reach = HANDLE_REACH * view.scale;
        if canvas.hovered || canvas.held {
            ui.set_cursor(Cursor::Cross);
        }
        if let Some(selection) = self.selection {
            if let Some(handle) = self.handle_at(selection, mouse, reach) {
                if canvas.hovered {
                    ui.set_cursor(handle.cursor());
                }
            }
        }
        if canvas.pressed && self.press(mouse, canvas.double_clicked, reach, context) {
            return;
        }
        if canvas.held {
            self.hold(mouse, context);
        }
        if input.released[0] && ui.is_active(canvas.id) {
            self.release(context);
        }
        if canvas.right_clicked || input.pressed[1] {
            if self.drag.is_some() {
                self.drag = None;
                self.lasso.clear();
            } else {
                self.close(None);
            }
            self.changed = true;
        }
        let keys = input.keys.clone();
        for key in keys {
            self.key(key.virtual_key, key.modifiers, context);
        }
    }

    fn press(&mut self, mouse: Point, double_clicked: bool, reach: f32, context: &mut Context) -> bool {
        if let Some(selection) = self.selection {
            match self.handle_at(selection, mouse, reach) {
                Some(handle) => self.adjust = Some((handle, mouse, selection)),
                None => {
                    self.selection = None;
                    self.drag = Some(Drag { start: self.snap(mouse, context), now: mouse, moved: false });
                }
            }
            if double_clicked && selection.contains(mouse) {
                self.capture(selection, Follow::Default, context);
                return true;
            }
        } else {
            let start = if self.mode == SnipMode::Freeform { mouse } else { self.snap(mouse, context) };
            self.drag = Some(Drag { start, now: start, moved: false });
            self.lasso = vec![mouse];
        }
        self.changed = true;
        false
    }

    fn hold(&mut self, mouse: Point, context: &Context) {
        if let Some((handle, from, original)) = self.adjust {
            let adjusted = handle.drag(original, mouse - from);
            self.selection =
                Some(snap_rect(rect_between(point(adjusted.x0, adjusted.y0), point(adjusted.x1, adjusted.y1))));
            self.changed = true;
        } else if self.drag.is_some() {
            let now = if self.mode == SnipMode::Freeform { mouse } else { self.snap(mouse, context) };
            if let Some(drag) = self.drag.as_mut() {
                drag.now = now;
                if drag.start.distance(now) >= DRAG_THRESHOLD {
                    drag.moved = true;
                }
            }
            if self.mode == SnipMode::Freeform
                && self.lasso.last().is_none_or(|last| last.distance(mouse) >= LASSO_STEP)
            {
                self.lasso.push(mouse);
            }
            self.changed = true;
        }
    }

    fn release(&mut self, context: &mut Context) {
        if self.adjust.take().is_some() {
            self.changed = true;
        } else if let Some(drag) = self.drag.take() {
            self.changed = true;
            if self.purpose == Purpose::Color {
                self.capture_color(context);
            } else if drag.moved {
                let picked = if self.mode == SnipMode::Freeform {
                    self.lasso_bounds()
                } else {
                    rect_between(drag.start, drag.now)
                };
                self.finish_selection(picked, context);
            } else if let Some(target) = self.click_target(context) {
                self.lasso.clear();
                self.finish_selection(target, context);
            }
        }
    }

    fn lasso_bounds(&self) -> Rect {
        self.lasso.iter().fold(rect(f32::MAX, f32::MAX, f32::MIN, f32::MIN), |hull, vertex| {
            rect(hull.x0.min(vertex.x), hull.y0.min(vertex.y), hull.x1.max(vertex.x + 1.0), hull.y1.max(vertex.y + 1.0))
        })
    }

    fn toolbar(&mut self, ui: &mut Ui, work: Rect, closing: Option<f32>, context: &mut Context) {
        const MODE_COUNT: f32 = SnipMode::ALL.len() as f32;
        const HIDDEN_TOP: f32 = 64.0;
        const TOP: f32 = 16.0;
        const LENS_REVEAL: f32 = 0.98;
        const DIVIDER_FADE_IN: f32 = 1.5;
        let theme = ui.theme;
        let shown = closing.is_none() && self.drag.as_ref().is_none_or(|drag| !drag.moved);
        let reveal = ui.spring_from(id("bar"), 0, 0.0, if shown { 1.0 } else { 0.0 }, speed::SMOOTH);
        if reveal <= VISIBLE {
            return;
        }
        let width = BAR_PADDING
            + MODE_COUNT * BUTTON_SIZE
            + GROUP_GAP
            + DELAY_WIDTH
            + GROUP_GAP
            + 2.0 * BUTTON_SIZE
            + GROUP_GAP
            + BUTTON_SIZE
            + BAR_PADDING;
        let y = lerp(work.y0 - HIDDEN_TOP, work.y0 + TOP, ease_out_cubic(reveal));
        let bar = rect_at(work.center().x - width * 0.5, y, width, BAR_HEIGHT);
        ui.block(id("bar-background"), bar);
        let glass = GlassStyle { brightness: 1.0 - self.dim.value, ..theme.bar };
        ui.painter.glass(bar, BAR_RADIUS, &glass, reveal);

        let mut x = bar.x0 + BAR_PADDING;
        let selected = SnipMode::ALL.iter().position(|candidate| *candidate == self.mode).unwrap_or(0);
        let lens = (shown && reveal > LENS_REVEAL)
            .then(|| (selected as u64, bar_slot(bar, x + BUTTON_SIZE * selected as f32, BUTTON_SIZE)));
        ui.lens(id("mode-lens"), lens, BUTTON_RADIUS, &glass);
        x = self.mode_buttons(ui, bar, x, selected, reveal, context);
        x += DIVIDER_BEFORE;
        divider(ui, bar, x, theme.divider.alpha(reveal * DIVIDER_FADE_IN));
        x += DIVIDER_AFTER;

        self.delay_button(ui, bar_slot(bar, x, DELAY_WIDTH), reveal, context);
        x += DELAY_WIDTH + DIVIDER_BEFORE;
        divider(ui, bar, x, theme.divider.alpha(reveal * DIVIDER_FADE_IN));
        x += DIVIDER_AFTER;

        if widgets::icon_button_styled(
            ui,
            id("history"),
            bar_slot(bar, x, BUTTON_SIZE),
            icon::HISTORY,
            "History",
            false,
            None,
            BUTTON_RADIUS,
        )
        .clicked
        {
            context.commands.push(Command::OpenHistory);
            self.close(None);
        }
        x += BUTTON_SIZE;
        if widgets::icon_button_styled(
            ui,
            id("settings"),
            bar_slot(bar, x, BUTTON_SIZE),
            icon::SETTINGS,
            "Settings",
            false,
            None,
            BUTTON_RADIUS,
        )
        .clicked
        {
            context.commands.push(Command::OpenSettings);
            self.close(None);
        }
        x += BUTTON_SIZE + DIVIDER_BEFORE;
        divider(ui, bar, x, theme.divider.alpha(reveal * DIVIDER_FADE_IN));
        x += DIVIDER_AFTER;
        if widgets::icon_button_styled(
            ui,
            id("close"),
            bar_slot(bar, x, BUTTON_SIZE),
            icon::CLOSE,
            "Close (Esc)",
            false,
            None,
            BUTTON_RADIUS,
        )
        .clicked
        {
            self.close(None);
        }
    }

    fn mode_buttons(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        mut x: f32,
        selected: usize,
        reveal: f32,
        context: &mut Context,
    ) -> f32 {
        let theme = ui.theme;
        for (i, mode) in SnipMode::ALL.iter().enumerate() {
            let slot = bar_slot(bar, x, BUTTON_SIZE);
            let response = ui.interact(sub(id("mode"), i), slot);
            let hover = ui.hover_amount(&response);
            let on = i == selected;
            let color = if on { theme.text } else { theme.text2.lerp(theme.text, hover) };
            ui.painter.icon(mode.icon(), slot.center(), widgets::GLYPH, color.alpha(reveal));
            ui.tooltip(&response, &format!("{} ({})", mode.label(), i + 1));
            if response.clicked {
                self.set_mode(*mode, context);
            }
            x += BUTTON_SIZE;
        }
        x
    }

    fn delay_button(&mut self, ui: &mut Ui, delay_slot: Rect, reveal: f32, context: &mut Context) {
        const GAP: f32 = 6.0;
        const CHEVRON: f32 = 10.0;
        const MENU_WIDTH: f32 = 170.0;
        let theme = ui.theme;
        let delay_menu = id("delay");
        if let Some(i) = ui.take_pick(delay_menu) {
            let seconds = DELAYS[i];
            if seconds > 0 {
                context.commands.push(Command::StartSnip {
                    mode: Some(self.mode),
                    delay: Some(seconds),
                    purpose: self.purpose,
                });
                self.close(None);
            }
        }
        let response = ui.interact(delay_menu, delay_slot);
        let hover = ui.hover_amount(&response);
        ui.painter.shape(delay_slot, delay_slot.height() * 0.5, theme.fill_hover.alpha(hover), None, None, 1.0);
        let label_width = ui.text_size("Delay", &theme::BODY).x + 1.0;
        let content_width = widgets::GLYPH + GAP + label_width + GAP + CHEVRON;
        let content_x = delay_slot.center().x - content_width * 0.5;
        ui.painter.icon(
            icon::TIMER,
            point(content_x + widgets::GLYPH * 0.5, delay_slot.center().y),
            widgets::GLYPH,
            theme.text.alpha(reveal),
        );
        let label_x = content_x + widgets::GLYPH + GAP;
        ui.painter.text(
            "Delay",
            rect(label_x, delay_slot.y0, label_x + label_width, delay_slot.y1),
            &theme::BODY,
            theme.text.alpha(reveal),
        );
        ui.painter.icon(
            icon::CHEVRON_DOWN,
            point(content_x + content_width - CHEVRON * 0.5, delay_slot.center().y + 1.0),
            CHEVRON,
            theme.text2.alpha(reveal),
        );
        ui.tooltip(&response, "Snip after a few seconds");
        if response.clicked {
            widgets::open_menu(ui, delay_menu);
        }
        let items = vec![
            MenuItem::new("No delay").checked(true),
            MenuItem::new("3 seconds").glyph(icon::TIMER),
            MenuItem::new("5 seconds").glyph(icon::TIMER),
            MenuItem::new("10 seconds").glyph(icon::TIMER),
        ];
        widgets::menu(ui, delay_menu, delay_slot, MENU_WIDTH, items);
    }

    fn action_bar(&mut self, ui: &mut Ui, placed: Rect, context: &mut Context) {
        const SLIDE: f32 = 8.0;
        let theme = ui.theme;
        let reveal = ui.spring_from(id("actions"), 0, 0.0, 1.0, speed::SMOOTH);
        let bar = placed.offset(point(0.0, (1.0 - reveal) * SLIDE));
        ui.block(id("actions-background"), bar);
        let glass = GlassStyle { brightness: 1.0 - self.dim.value, ..theme.bar };
        ui.painter.glass(bar, BAR_RADIUS, &glass, reveal);
        let mut button_x = bar.x0 + BAR_PADDING;
        for (i, (glyph, tip, follow)) in ACTIONS.iter().enumerate() {
            let slot = rect_at(button_x, bar.y0 + BAR_PADDING, BUTTON_SIZE, BUTTON_HEIGHT);
            let last = i == ACTIONS.len() - 1;
            let response = widgets::icon_button_styled(
                ui,
                sub(id("action"), i),
                slot,
                *glyph,
                tip,
                last,
                None,
                slot.height() * 0.5,
            );
            if response.clicked {
                if let Some(selection) = self.selection {
                    self.capture(selection, *follow, context);
                }
                return;
            }
            button_x += BUTTON_SIZE;
        }
        button_x += DIVIDER_BEFORE;
        divider(ui, bar, button_x, theme.divider);
        button_x += DIVIDER_AFTER;
        let cancel_slot = rect_at(button_x, bar.y0 + BAR_PADDING, BUTTON_SIZE, BUTTON_HEIGHT);
        if widgets::icon_button_styled(
            ui,
            id("action-cancel"),
            cancel_slot,
            icon::CLOSE,
            "Cancel (Esc)",
            false,
            None,
            cancel_slot.height() * 0.5,
        )
        .clicked
        {
            self.close(None);
        }
    }

    fn draw_loupe(
        &mut self,
        ui: &mut Ui,
        texture: &Texture,
        cursor: Point,
        bounds: Rect,
        context: &Context,
        frozen_origin: POINT,
    ) {
        const CELLS: f32 = 15.0;
        const INFO_HEIGHT: f32 = 46.0;
        const INFO_GAP: f32 = 6.0;
        const EDGE_GAP: f32 = 8.0;
        const RADIUS: f32 = 12.0;
        const SHADOW_OPACITY: f32 = 0.45;
        const SHADOW_OFFSET: f32 = 6.0;
        const SHADOW_SOFTNESS: f32 = 22.0;
        const GRID_ALPHA: f32 = 0.22;
        const CENTER_RING_ALPHA: f32 = 0.8;
        const INFO_RADIUS: f32 = 10.0;
        const SWATCH: f32 = 14.0;
        const SWATCH_RADIUS: f32 = 4.0;
        const SWATCH_EDGE_ALPHA: f32 = 0.6;
        const SWATCH_X: f32 = 17.0;
        const SWATCH_Y: f32 = 15.0;
        const TEXT_X: f32 = 32.0;
        const TEXT_RIGHT_INSET: f32 = 8.0;
        const HEX_TOP: f32 = 5.0;
        const HEX_BOTTOM: f32 = 25.0;
        const COORDINATES_TOP: f32 = 22.0;
        const COORDINATES_BOTTOM_INSET: f32 = 4.0;
        let theme = ui.theme;
        let cell = context.settings.magnifier_zoom as f32;
        let size = CELLS * cell;
        let mut x = cursor.x + MAGNIFIER_GAP;
        let mut y = cursor.y + MAGNIFIER_GAP;
        if x + size > bounds.x1 - EDGE_GAP {
            x = cursor.x - MAGNIFIER_GAP - size;
        }
        if y + size + INFO_HEIGHT + INFO_GAP > bounds.y1 - EDGE_GAP {
            y = cursor.y - MAGNIFIER_GAP - size - INFO_HEIGHT - INFO_GAP;
        }
        let reveal = ui.spring_from(id("loupe"), 0, 0.0, 1.0, speed::QUICK);
        let zoom_area = rect_at(x, y, size, size);
        let half = (CELLS / 2.0).floor();
        let (pixel_x, pixel_y) =
            (self.cursor.x.floor() - frozen_origin.x as f32, self.cursor.y.floor() - frozen_origin.y as f32);
        let source = rect(pixel_x - half, pixel_y - half, pixel_x + half + 1.0, pixel_y + half + 1.0);
        ui.painter.shape(
            zoom_area,
            RADIUS,
            Color::BLACK,
            None,
            Some(Shadow::new(SHADOW_OPACITY, SHADOW_OFFSET, SHADOW_SOFTNESS)),
            reveal,
        );
        let grid = Some((cell, GRID_ALPHA, Color::BLACK));
        ui.painter.image(
            texture,
            zoom_area,
            source,
            &ImageOptions { opaque: true, nearest: true, radius: RADIUS, opacity: reveal, grid, ..Default::default() },
        );
        ui.painter.shape(
            zoom_area,
            RADIUS,
            Color::TRANSPARENT,
            Some((1.0, Color::WHITE.alpha(0.5 * reveal))),
            None,
            1.0,
        );
        let center = rect_at(zoom_area.x0 + half * cell, zoom_area.y0 + half * cell, cell, cell);
        ui.painter.shape(
            center.grow(1.0),
            0.0,
            Color::TRANSPARENT,
            Some((1.0, Color::BLACK.alpha(CENTER_RING_ALPHA * reveal))),
            None,
            1.0,
        );
        ui.painter.shape(center, 0.0, Color::TRANSPARENT, Some((1.0, Color::WHITE.alpha(reveal))), None, 1.0);

        let Some(frozen) = &self.frozen else { return };
        let pixel = frozen.image.pixel(pixel_x as i32, pixel_y as i32);
        let hex = format!("#{:02X}{:02X}{:02X}", pixel[2], pixel[1], pixel[0]);
        let info_area = rect_at(zoom_area.x0, zoom_area.y1 + INFO_GAP, size, INFO_HEIGHT);
        let glass = GlassStyle { brightness: 1.0 - self.dim.value, ..theme.bar };
        ui.painter.glass(info_area, INFO_RADIUS, &GlassStyle { max_bezel: 8.0, ..glass }, reveal);
        let swatch = Rect::centered(point(info_area.x0 + SWATCH_X, info_area.y0 + SWATCH_Y), SWATCH, SWATCH);
        ui.painter.shape(
            swatch,
            SWATCH_RADIUS,
            rgb8(pixel[2], pixel[1], pixel[0]),
            Some((1.0, Color::WHITE.alpha(SWATCH_EDGE_ALPHA))),
            None,
            reveal,
        );
        ui.painter.text(
            &hex,
            rect(
                info_area.x0 + TEXT_X,
                info_area.y0 + HEX_TOP,
                info_area.x1 - TEXT_RIGHT_INSET,
                info_area.y0 + HEX_BOTTOM,
            ),
            &theme::MONOSPACE,
            theme.text.alpha(reveal),
        );
        let coordinates = format!("{}, {}", self.cursor.x as i32, self.cursor.y as i32);
        ui.painter.text(
            &coordinates,
            rect(
                info_area.x0 + TEXT_X,
                info_area.y0 + COORDINATES_TOP,
                info_area.x1 - TEXT_RIGHT_INSET,
                info_area.y1 - COORDINATES_BOTTOM_INSET,
            ),
            &theme::MONOSPACE,
            theme.text2.alpha(reveal),
        );
    }
}

/// whole device pixels
fn outline(ui: &mut Ui, area: Rect, one: f32) {
    ui.painter.shape(area.grow(2.0 * one), 0.0, Color::TRANSPARENT, Some((one, INK)), None, 1.0);
    ui.painter.shape(area.grow(one), 0.0, Color::TRANSPARENT, Some((one, Color::WHITE.alpha(LINE_ALPHA))), None, 1.0);
}

fn draw_flight(ui: &mut Ui, texture: &Texture, view: View, closing: &Closing, elapsed: f32, frozen_origin: POINT) {
    const SHRINK_TO: f32 = 0.92;
    const FADE_FROM: f32 = 0.85;
    const RADIUS: f32 = 8.0;
    const SHADOW_OPACITY: f32 = 0.35;
    const SHADOW_OFFSET: f32 = 6.0;
    const SHADOW_SOFTNESS: f32 = 24.0;
    const EDGE_ALPHA: f32 = 0.35;
    let progress = ease_in_out(elapsed / CLOSE_SECONDS);
    let to = closing.to.unwrap_or_else(|| {
        Rect::centered(closing.from.center(), closing.from.width() * SHRINK_TO, closing.from.height() * SHRINK_TO)
    });
    let area = view.local_rect(closing.from.lerp(&to, progress));
    let flight_source = rect(
        closing.from.x0 - frozen_origin.x as f32,
        closing.from.y0 - frozen_origin.y as f32,
        closing.from.x1 - frozen_origin.x as f32,
        closing.from.y1 - frozen_origin.y as f32,
    );
    let alpha = if closing.to.is_some() { 1.0 - smoothstep(FADE_FROM, 1.0, progress) } else { 1.0 - progress };
    let radius = RADIUS * progress;
    ui.painter.shape(
        area,
        radius,
        Color::TRANSPARENT,
        None,
        Some(Shadow::new(SHADOW_OPACITY * progress * alpha, SHADOW_OFFSET, SHADOW_SOFTNESS)),
        1.0,
    );
    let flight_options = ImageOptions { opaque: true, radius, opacity: alpha, ..Default::default() };
    ui.painter.image(texture, area, flight_source, &flight_options);
    ui.painter.shape(
        area,
        radius,
        Color::TRANSPARENT,
        Some((1.0, Color::WHITE.alpha(EDGE_ALPHA * progress * alpha))),
        None,
        1.0,
    );
}

fn bar_slot(bar: Rect, x: f32, width: f32) -> Rect {
    rect_at(x, bar.y0 + BAR_PADDING, width, BUTTON_HEIGHT)
}

fn action_bar_rect(selection: Rect, bounds: Rect) -> Rect {
    const SELECTION_GAP: f32 = 12.0;
    const EDGE_GAP: f32 = 8.0;
    const MIN_ROOM: f32 = 4.0;
    let width = BAR_PADDING + BUTTON_SIZE * ACTIONS.len() as f32 + GROUP_GAP + BUTTON_SIZE + BAR_PADDING;
    let height = BAR_HEIGHT;
    let mut y = selection.y1 + SELECTION_GAP;
    if y + height > bounds.y1 - EDGE_GAP {
        y = (selection.y0 - SELECTION_GAP - height).max(bounds.y0 + EDGE_GAP);
        if y + height > selection.y0 - MIN_ROOM && selection.y1 + SELECTION_GAP + height > bounds.y1 {
            y = selection.y1 - height - SELECTION_GAP;
        }
    }
    let x =
        (selection.x1 - width).clamp(bounds.x0 + EDGE_GAP, (bounds.x1 - width - EDGE_GAP).max(bounds.x0 + EDGE_GAP));
    rect_at(x, y, width, height)
}

fn divider(ui: &mut Ui, bar: Rect, x: f32, color: Color) {
    ui.painter.fill(rect(x, bar.y0 + DIVIDER_INSET, x + 1.0, bar.y1 - DIVIDER_INSET), color);
}

fn size_label(ui: &mut Ui, area: Rect, width: u32, height: u32, bounds: Rect, bar: Option<Rect>) {
    const HEIGHT: f32 = 24.0;
    const RADIUS: f32 = HEIGHT * 0.5;
    const PADDING: f32 = 18.0;
    const GAP: f32 = 8.0;
    const EDGE_GAP: f32 = 4.0;
    const FILL: Color = rgba(0.08, 0.08, 0.1, 0.82);
    const EDGE_ALPHA: f32 = 0.12;
    const SHADOW_OPACITY: f32 = 0.3;
    const SHADOW_SOFTNESS: f32 = 8.0;
    const TEXT_ALPHA: f32 = 0.95;
    let text = format!("{width} \u{00D7} {height}");
    let size = ui.text_size(&text, &theme::CAPTION);
    let pill_width = size.x + PADDING;
    let (mut x, y) = match bar {
        Some(bar) => {
            let left = bar.x0 - GAP - pill_width;
            let x = if left >= bounds.x0 + EDGE_GAP { left } else { bar.x1 + GAP };
            (x, bar.center().y - HEIGHT * 0.5)
        }
        None => {
            let mut x = area.x1 - pill_width;
            let mut y = area.y1 + GAP;
            if y + HEIGHT > bounds.y1 - EDGE_GAP {
                y = area.y1 - HEIGHT - GAP;
                x = area.x1 - pill_width - GAP;
            }
            (x, y)
        }
    };
    x = x.clamp(bounds.x0 + EDGE_GAP, bounds.x1 - pill_width - EDGE_GAP);
    let pill = rect_at(x, y, pill_width, HEIGHT);
    ui.painter.shape(
        pill,
        RADIUS,
        FILL,
        Some((1.0, Color::WHITE.alpha(EDGE_ALPHA))),
        Some(Shadow::new(SHADOW_OPACITY, 2.0, SHADOW_SOFTNESS)),
        1.0,
    );
    ui.painter.text(&text, pill, &theme::CAPTION.center(), Color::WHITE.alpha(TEXT_ALPHA));
}
