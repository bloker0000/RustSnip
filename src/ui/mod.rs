// immediate mode, lasting state lives in UiState
pub mod animation;
pub mod color_picker;
pub mod theme;
pub mod widgets;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use crate::geometry::*;
use crate::graphics::painter::{GlassStyle, Painter};
use crate::graphics::text::{TextStyle, UNLIMITED_LENGTH};
use animation::{RectSpring, Spring};
use theme::Theme;

pub type Id = u64;

pub fn id(part: impl Hash) -> Id {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    part.hash(&mut hasher);
    hasher.finish() | 1
}

pub fn sub(parent: Id, part: impl Hash) -> Id {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parent.hash(&mut hasher);
    part.hash(&mut hasher);
    hasher.finish() | 1
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub win: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Key {
    pub virtual_key: u16,
    pub modifiers: Modifiers,
}

/// left, right and middle
pub const MOUSE_BUTTON_COUNT: usize = 3;

#[derive(Clone, Debug, Default)]
pub struct Input {
    pub mouse: Point,
    pub inside: bool,
    pub down: [bool; MOUSE_BUTTON_COUNT],
    pub pressed: [bool; MOUSE_BUTTON_COUNT],
    pub released: [bool; MOUSE_BUTTON_COUNT],
    pub clicks: u32,
    pub wheel: f32,
    pub wheel_x: f32,
    pub keys: Vec<Key>,
    pub chars: Vec<char>,
    pub modifiers: Modifiers,
    pub focused: bool,
    pub press_position: Point,
}

impl Input {
    pub fn end_frame(&mut self) {
        self.pressed = [false; MOUSE_BUTTON_COUNT];
        self.released = [false; MOUSE_BUTTON_COUNT];
        self.wheel = 0.0;
        self.wheel_x = 0.0;
        self.keys.clear();
        self.chars.clear();
    }

    pub fn key(&self, virtual_key: u16) -> bool {
        self.keys.iter().any(|key| key.virtual_key == virtual_key && !key.modifiers.ctrl && !key.modifiers.alt)
    }

    pub fn ctrl_key(&self, virtual_key: u8) -> bool {
        self.keys.iter().any(|key| key.virtual_key == virtual_key as u16 && key.modifiers.ctrl && !key.modifiers.alt)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cursor {
    #[default]
    Arrow,
    Hand,
    IBeam,
    Cross,
    Move,
    ResizeHorizontal,
    ResizeVertical,
    ResizeDiagonalDown,
    ResizeDiagonalUp,
}

struct LensSlot {
    key: u64,
    rect: RectSpring,
    fade: f32,
    fade_to: f32,
    grow: f32,
    used: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Client,
    Caption,
    Through,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Response {
    pub id: Id,
    pub rect: Rect,
    pub hovered: bool,
    pub pressed: bool,
    pub held: bool,
    pub clicked: bool,
    pub double_clicked: bool,
    pub right_clicked: bool,
}

#[derive(Clone, Debug, Default)]
pub struct TextEdit {
    pub id: Id,
    /// byte offsets into the text
    pub cursor: usize,
    pub anchor: usize,
    pub scroll: f32,
    pub blink: Option<Instant>,
    pub dragging: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    pub offset: Spring,
    pub content: f32,
    pub view: f32,
    pub bar_drag: Option<(f32, f32)>,
}

pub struct UiState {
    pub hovered: Id,
    hot_next: Id,
    pub active: Id,
    pub focus: Id,
    focus_touched: bool,
    springs: HashMap<(Id, u8), (Spring, u32)>,
    lenses: HashMap<Id, LensSlot>,
    frame: u32,
    pub animating: bool,
    pub wake_at: Option<Instant>,
    hover_since: (Id, Instant),
    pub edit: TextEdit,
    pub scrolls: HashMap<Id, Scroll>,
    pub cursor: Cursor,
    pub regions: Vec<(Rect, Hit)>,
    pub popup: Option<Id>,
    pub tooltip: Option<(Id, String, Rect)>,
    wheel_taken: bool,
    pub last_press: Option<(Id, Instant)>,
    pub pick: Option<(Id, usize)>,
    pub snap: Option<crate::graphics::texture::Texture>,
}

impl Default for UiState {
    fn default() -> UiState {
        UiState {
            hovered: 0,
            hot_next: 0,
            active: 0,
            focus: 0,
            focus_touched: false,
            springs: HashMap::new(),
            lenses: HashMap::new(),
            frame: 0,
            animating: false,
            wake_at: None,
            hover_since: (0, Instant::now()),
            edit: TextEdit::default(),
            scrolls: HashMap::new(),
            cursor: Cursor::Arrow,
            regions: Vec::new(),
            popup: None,
            tooltip: None,
            wheel_taken: false,
            last_press: None,
            pick: None,
            snap: None,
        }
    }
}

impl UiState {
    pub fn wake_in(&mut self, delay: Duration) {
        let at = Instant::now() + delay;
        self.wake_at = Some(self.wake_at.map_or(at, |earlier| earlier.min(at)));
    }
}

type Deferred<'a> = Box<dyn FnOnce(&mut Ui<'a>) + 'a>;

pub struct Ui<'a> {
    pub painter: Painter<'a>,
    pub state: &'a mut UiState,
    pub input: &'a Input,
    pub theme: &'a Theme,
    pub frame_seconds: f32,
    pub now: Instant,
    clips: Vec<Rect>,
    deferred: Vec<Deferred<'a>>,
}

const TOOLTIP_DELAY: Duration = Duration::from_millis(550);
const SPRING_KEEP_FRAMES: u32 = 240;

pub mod spring_slot {
    pub const ON: u8 = 1;
    pub const FLIP: u8 = 3;
    /// shares FLIP, no id uses both
    pub const APPEAR: u8 = 3;
    pub const TOOLS: u8 = 4;
    pub const FOCUS: u8 = 5;
    pub const SCROLLBAR_WIDTH: u8 = 7;
    pub const SCROLLBAR_SHOWN: u8 = 8;
    pub const SELECTED: u8 = 9;
    pub const MENU_REVEAL: u8 = 90;
    /// above every slot widgets use
    pub const HOVER: u8 = 200;
    pub const PRESS: u8 = 201;
}

impl<'a> Ui<'a> {
    pub fn new(
        painter: Painter<'a>,
        state: &'a mut UiState,
        input: &'a Input,
        theme: &'a Theme,
        elapsed: f32,
    ) -> Ui<'a> {
        state.frame = state.frame.wrapping_add(1);
        state.animating = false;
        state.wake_at = None;
        state.cursor = Cursor::Arrow;
        state.regions.clear();
        state.hot_next = 0;
        state.wheel_taken = false;
        state.focus_touched = false;
        if !input.inside && !input.down.iter().any(|held| *held) {
            state.hovered = 0;
        }
        Ui {
            painter,
            state,
            input,
            theme,
            frame_seconds: elapsed.min(animation::MAX_FRAME_SECONDS),
            now: Instant::now(),
            clips: Vec::new(),
            deferred: Vec::new(),
        }
    }

    pub fn finish(mut self) -> Painter<'a> {
        while !self.deferred.is_empty() {
            let layers = std::mem::take(&mut self.deferred);
            for layer in layers {
                layer(&mut self);
            }
        }
        self.tooltip_layer();
        let state = &mut *self.state;
        if state.hovered != state.hot_next {
            state.hover_since = (state.hot_next, self.now);
        }
        state.hovered = state.hot_next;
        if self.input.released[0] || !self.input.down[0] {
            state.active = 0;
        }
        if self.input.pressed[0] && !state.focus_touched {
            state.focus = 0;
        }
        if state.focus == 0 {
            state.edit.id = 0;
        }
        let frame = state.frame;
        state.springs.retain(|_, (_, used)| frame.wrapping_sub(*used) < SPRING_KEEP_FRAMES);
        state.lenses.retain(|_, lens| frame.wrapping_sub(lens.used) < SPRING_KEEP_FRAMES);
        self.painter
    }

    pub fn defer(&mut self, draw: impl FnOnce(&mut Ui<'a>) + 'a) {
        self.deferred.push(Box::new(draw));
    }

    pub fn clip(&self) -> Rect {
        const EVERYWHERE: f32 = 1e6;
        self.clips.last().copied().unwrap_or(rect(-EVERYWHERE, -EVERYWHERE, EVERYWHERE, EVERYWHERE))
    }

    pub fn push_clip(&mut self, area: Rect) {
        let clipped = area.intersect(&self.clip());
        self.clips.push(clipped);
        self.painter.push_clip(clipped);
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
        self.painter.pop_clip();
    }

    pub fn mouse(&self) -> Point {
        self.input.mouse
    }

    /// ignores whats on top
    pub fn mouse_in(&self, area: Rect) -> bool {
        self.input.inside && area.intersect(&self.clip()).contains(self.input.mouse)
    }

    pub fn block(&mut self, id: Id, area: Rect) {
        if self.mouse_in(area) {
            self.state.hot_next = id;
        }
    }

    pub fn interact(&mut self, id: Id, area: Rect) -> Response {
        let inside = self.mouse_in(area);
        if inside {
            self.state.hot_next = id;
        }
        if self.state.regions.iter().any(|(region, hit)| *hit == Hit::Caption && !region.intersect(&area).is_empty()) {
            self.state.regions.push((area.intersect(&self.clip()), Hit::Client));
        }
        let input = self.input;
        let state = &mut *self.state;
        let hovered = state.hovered == id && inside && (state.active == 0 || state.active == id);
        let mut response = Response { id, rect: area, hovered, ..Default::default() };
        if hovered && input.pressed[0] {
            state.active = id;
            response.pressed = true;
            if input.clicks >= 2 {
                if let Some((last, _)) = state.last_press {
                    response.double_clicked = last == id;
                }
            }
            state.last_press = Some((id, self.now));
        }
        response.held = state.active == id && input.down[0];
        response.clicked = state.active == id && input.released[0] && inside;
        response.right_clicked = hovered && input.pressed[1];
        response
    }

    pub fn is_active(&self, id: Id) -> bool {
        self.state.active == id
    }

    pub fn caption(&mut self, area: Rect) {
        self.state.regions.push((area, Hit::Caption));
    }

    pub fn see_through(&mut self, area: Rect) {
        self.state.regions.push((area, Hit::Through));
    }

    pub fn set_cursor(&mut self, cursor: Cursor) {
        self.state.cursor = cursor;
    }

    pub fn take_focus(&mut self, id: Id) {
        self.state.focus = id;
        self.state.focus_touched = true;
    }

    pub fn has_focus(&self, id: Id) -> bool {
        self.state.focus == id
    }

    pub fn keep_focus(&mut self, id: Id) {
        if self.state.focus == id {
            self.state.focus_touched = true;
        }
    }

    pub fn wheel(&mut self) -> f32 {
        if self.state.wheel_taken {
            0.0
        } else {
            self.input.wheel
        }
    }

    pub fn take_wheel(&mut self) {
        self.state.wheel_taken = true;
    }

    pub fn wake_in(&mut self, delay: Duration) {
        self.state.wake_in(delay);
    }

    pub fn animate(&mut self) {
        self.state.animating = true;
    }

    fn spring_entry(&mut self, id: Id, slot: u8, initial: f32) -> &mut (Spring, u32) {
        let frame = self.state.frame;
        let entry = self.state.springs.entry((id, slot)).or_insert((Spring::new(initial), frame));
        entry.1 = frame;
        entry
    }

    pub fn spring_from(&mut self, id: Id, slot: u8, initial: f32, target: f32, stiffness: f32) -> f32 {
        let speed = self.theme.speed;
        let elapsed = self.frame_seconds;
        let (spring, _) = self.spring_entry(id, slot, initial);
        spring.target = target;
        if speed <= 0.0 {
            spring.set(target);
        } else {
            spring.step(elapsed, stiffness * speed.sqrt());
        }
        let (value, settled) = (spring.value, spring.settled());
        if !settled {
            self.state.animating = true;
        }
        value
    }

    pub fn spring(&mut self, id: Id, slot: u8, target: f32, stiffness: f32) -> f32 {
        self.spring_from(id, slot, target, target, stiffness)
    }

    pub fn spring_set(&mut self, id: Id, slot: u8, value: f32) {
        self.spring_entry(id, slot, value).0.set(value);
    }

    pub fn hover_amount(&mut self, response: &Response) -> f32 {
        let target = if response.hovered || response.held { 1.0 } else { 0.0 };
        self.spring(response.id, spring_slot::HOVER, target, animation::speed::QUICK)
    }

    pub fn press_amount(&mut self, response: &Response) -> f32 {
        let target = if response.held && response.hovered { 1.0 } else { 0.0 };
        self.spring(response.id, spring_slot::PRESS, target, animation::speed::SNAPPY)
    }

    pub fn glass_on_self(&mut self, area: Rect, radius: f32, style: &GlassStyle, opacity: f32) {
        let screen = self.painter.backdrop.clone();
        self.backdrop_from_self();
        self.painter.glass(area, radius, style, opacity);
        self.painter.backdrop = screen;
    }

    /// moves like the rustyfiles lens
    pub fn lens(&mut self, id: Id, at: Option<(u64, Rect)>, radius: f32, style: &GlassStyle) -> Option<(Rect, f32)> {
        // a resting lens draws the same pixels
        const SETTLE_PIXELS: f32 = 0.25;
        let speed = self.theme.speed;
        let animate = speed > 0.0;
        let at = at.filter(|(_, area)| {
            !area.is_empty() && [area.x0, area.y0, area.x1, area.y1].iter().all(|value| value.is_finite())
        });
        let mut slot = match (self.state.lenses.remove(&id), at) {
            (None, Some((key, area))) => {
                let fade = if animate { 0.0 } else { 1.0 };
                LensSlot { key, rect: RectSpring::at(area), fade, fade_to: 1.0, grow: fade, used: 0 }
            }
            (Some(mut lens), Some((key, area))) => {
                lens.fade_to = 1.0;
                if !animate {
                    lens.fade = 1.0;
                    lens.grow = 1.0;
                }
                if key == lens.key {
                    if lens.rect.settled() {
                        lens.rect.snap(area);
                    } else {
                        lens.rect.follow(area);
                    }
                } else {
                    lens.key = key;
                    if animate {
                        lens.rect.slide_to(area);
                    } else {
                        lens.rect.snap(area);
                    }
                }
                lens
            }
            (Some(mut lens), None) if animate => {
                lens.fade_to = 0.0;
                lens
            }
            _ => return None,
        };

        let gain = speed.sqrt();
        let elapsed = self.frame_seconds.clamp(0.0, animation::MAX_STEP);
        slot.rect.step(elapsed, gain, SETTLE_PIXELS / self.painter.scale);
        let step = elapsed * gain / animation::FADE_SECONDS;
        slot.fade = if slot.fade < slot.fade_to {
            (slot.fade + step).min(slot.fade_to)
        } else {
            (slot.fade - step).max(slot.fade_to)
        };
        slot.grow = (slot.grow + step).min(1.0);
        if slot.fade_to == 0.0 && slot.fade <= 0.0 {
            return None;
        }
        if !slot.rect.settled() || slot.fade != slot.fade_to || slot.grow < 1.0 {
            self.state.animating = true;
        }
        let current = slot.rect.rect();
        let scale = animation::GROW_FROM + (1.0 - animation::GROW_FROM) * smoothstep(0.0, 1.0, slot.grow);
        let shown = Rect::centered(current.center(), current.width() * scale, current.height() * scale);
        let opacity = smoothstep(0.0, 1.0, slot.fade);
        slot.used = self.state.frame;
        self.state.lenses.insert(id, slot);
        self.painter.lens(shown, radius * scale, style, opacity);
        Some((shown, opacity))
    }

    pub fn backdrop_from_self(&mut self) {
        let graphics = self.painter.graphics;
        let (width, height) = self.painter.target_size();
        let fits = self.state.snap.as_ref().is_some_and(|snap| snap.width == width && snap.height == height);
        if !fits {
            self.state.snap = crate::graphics::texture::Texture::new(graphics, width, height, true, false).ok();
        }
        if let Some(snap) = &self.state.snap {
            self.painter.snapshot(snap);
        }
    }

    pub fn take_pick(&mut self, id: Id) -> Option<usize> {
        match self.state.pick {
            Some((owner, index)) if owner == id => {
                self.state.pick = None;
                Some(index)
            }
            _ => None,
        }
    }

    pub fn text_size(&self, text: &str, style: &TextStyle) -> Point {
        let (width, height) = self.painter.graphics.text.size(text, style, UNLIMITED_LENGTH);
        point(width, height)
    }

    pub fn tooltip(&mut self, response: &Response, text: &str) {
        if !response.hovered || self.input.down[0] {
            return;
        }
        let (since_id, since) = self.state.hover_since;
        if since_id != response.id {
            self.wake_in(TOOLTIP_DELAY);
            return;
        }
        let waited = self.now.duration_since(since);
        if waited < TOOLTIP_DELAY {
            self.wake_in(TOOLTIP_DELAY - waited);
            return;
        }
        self.state.tooltip = Some((response.id, text.to_string(), response.rect));
    }

    fn tooltip_layer(&mut self) {
        const HORIZONTAL_PADDING: f32 = 20.0;
        const VERTICAL_PADDING: f32 = 12.0;
        const EDGE_GAP: f32 = 4.0;
        const ANCHOR_GAP: f32 = 6.0;
        const SLIDE: f32 = 4.0;
        const RADIUS: f32 = 6.0;
        const FILL_ALPHA: f32 = 0.96;
        const SHADOW_OPACITY: f32 = 0.3;
        const SHADOW_OFFSET: f32 = 3.0;
        const SHADOW_SOFTNESS: f32 = 12.0;
        let tip = self.state.tooltip.take();
        let shown = tip.as_ref().map_or(0, |tip| tip.0);
        let appear = self.spring(id("tooltip"), 0, if shown != 0 { 1.0 } else { 0.0 }, animation::speed::QUICK);
        let Some((_, text, anchor)) = tip else { return };
        let style = theme::CAPTION;
        let size = self.text_size(&text, &style);
        let (width, height) = (size.x + HORIZONTAL_PADDING, size.y + VERTICAL_PADDING);
        let bounds = self.painter.bounds();
        let mut x = (anchor.center().x - width * 0.5).clamp(bounds.x0 + EDGE_GAP, bounds.x1 - width - EDGE_GAP);
        let mut y = anchor.y1 + ANCHOR_GAP;
        if y + height > bounds.y1 - EDGE_GAP {
            y = anchor.y0 - height - ANCHOR_GAP;
        }
        x = x.max(bounds.x0 + EDGE_GAP);
        let area = rect_at(x, y + (1.0 - appear) * SLIDE, width, height);
        let theme = self.theme;
        self.painter.shape(
            area,
            RADIUS,
            theme.solid.with_alpha(FILL_ALPHA),
            Some((1.0, theme.stroke)),
            Some(crate::graphics::painter::Shadow::new(SHADOW_OPACITY, SHADOW_OFFSET, SHADOW_SOFTNESS)),
            appear,
        );
        self.painter.text(&text, area, &style.center(), theme.text.alpha(appear));
    }
}
