use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;

use crate::app::{Command, Context};
use crate::export::SnipInfo;
use crate::frame;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::painter::{ImageOptions, Painter, Shadow};
use crate::graphics::text::{weight, Font, TextStyle};
use crate::graphics::texture::Texture;
use crate::image::{Image, BYTES_PER_PIXEL};
use crate::ui::animation::{speed, VISIBLE};
use crate::ui::color_picker::{self, Picked, Ring};
use crate::ui::widgets::{self, icon, Kind, MenuItem};
use crate::ui::{id, spring_slot, sub, theme, Cursor, Id, Input, Response, Ui};
use crate::window::{Event, Style, Window, WindowOptions};

pub const TOOLBAR_HEIGHT: f32 = 52.0;
pub const FIT_MARGIN: f32 = 48.0;
const BUTTON: f32 = 36.0;
const SEPARATOR_GAP: f32 = 17.0;
const SWATCH: f32 = 28.0;
const DOT_WIDTH: f32 = 28.0;
const SLIDER_MIN_WIDTH: f32 = 64.0;
const SLIDER_MAX_WIDTH: f32 = 112.0;
const PALETTE: [u32; 8] = [0xFF4D4D, 0xFF9F1C, 0xFFD60A, 0x34C759, 0x0A84FF, 0xBF5AF2, 0xFFFFFF, 0x1C1C1E];
const COLOR_NAMES: [&str; 8] = ["Red", "Orange", "Yellow", "Green", "Blue", "Purple", "White", "Black"];
const WIDTHS: [f32; 7] = [2.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0];
pub const WIDTH_RANGE: RangeInclusive<f32> = 1.0..=32.0;
pub const WIDTH_STEP: f32 = 1.0;
const UNDO_LIMIT: usize = 200;
const HIT_TOLERANCE: f32 = 6.0;
const MIN_ZOOM: f32 = 0.05;
const MAX_ZOOM: f32 = 32.0;
const ZOOM_STEP: f32 = 1.25;
const WHEEL_ZOOM_STEP: f32 = 1.15;
const WHEEL_SCROLL: f32 = 60.0;
const PEN_STEP: f32 = 1.5;
const MIN_SHAPE: f32 = 3.0;
const CROP_REACH: f32 = 10.0;
const CORNER_REACH: f32 = 1.5;
const MIN_CROP: f32 = 2.0;
const GROUP_GAP: f32 = 8.0;
const MARKER_WIDTH: f32 = 3.5;
const MARKER_ALPHA: f32 = 0.42;

#[derive(Clone, Copy)]
enum CropGrip {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Left,
    Right,
    Top,
    Bottom,
    Inside,
    Outside,
}

impl CropGrip {
    fn at(crop: Rect, mouse: Point, reach: f32) -> CropGrip {
        let corners = [
            (point(crop.x0, crop.y0), CropGrip::TopLeft),
            (point(crop.x1, crop.y0), CropGrip::TopRight),
            (point(crop.x0, crop.y1), CropGrip::BottomLeft),
            (point(crop.x1, crop.y1), CropGrip::BottomRight),
        ];
        if let Some((_, corner)) = corners.iter().find(|(at, _)| at.distance(mouse) <= reach * CORNER_REACH) {
            *corner
        } else if (mouse.x - crop.x0).abs() <= reach {
            CropGrip::Left
        } else if (mouse.x - crop.x1).abs() <= reach {
            CropGrip::Right
        } else if (mouse.y - crop.y0).abs() <= reach {
            CropGrip::Top
        } else if (mouse.y - crop.y1).abs() <= reach {
            CropGrip::Bottom
        } else if crop.contains(mouse) {
            CropGrip::Inside
        } else {
            CropGrip::Outside
        }
    }

    fn drag(self, original: Rect, from: Point, mouse: Point) -> Rect {
        let delta = mouse - from;
        let mut crop = original;
        match self {
            CropGrip::TopLeft => {
                crop.x0 += delta.x;
                crop.y0 += delta.y;
            }
            CropGrip::TopRight => {
                crop.x1 += delta.x;
                crop.y0 += delta.y;
            }
            CropGrip::BottomLeft => {
                crop.x0 += delta.x;
                crop.y1 += delta.y;
            }
            CropGrip::BottomRight => {
                crop.x1 += delta.x;
                crop.y1 += delta.y;
            }
            CropGrip::Left => crop.x0 += delta.x,
            CropGrip::Right => crop.x1 += delta.x,
            CropGrip::Top => crop.y0 += delta.y,
            CropGrip::Bottom => crop.y1 += delta.y,
            CropGrip::Inside => crop = original.offset(delta),
            CropGrip::Outside => crop = rect_between(from, mouse),
        }
        crop.normalized()
    }
}
/// glyph, label, shortcut
const ACTIONS: [(char, &str, &str, Action); 5] = [
    (icon::OPEN_WITH, "Open in another app", "", Action::External),
    (icon::TEXT, "Copy text", "", Action::Text),
    (icon::PIN, "Pin to screen", "", Action::Pin),
    (icon::SAVE_AS, "Save as", "Ctrl+Shift+S", Action::SaveAs),
    (icon::SAVE, "Save", "Ctrl+S", Action::Save),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlighter,
    Arrow,
    Line,
    Rect,
    Ellipse,
    Text,
    Step,
    Pixelate,
    Crop,
    Eraser,
}

impl Tool {
    const ALL: [Tool; 11] = [
        Tool::Pen,
        Tool::Highlighter,
        Tool::Arrow,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Text,
        Tool::Step,
        Tool::Pixelate,
        Tool::Crop,
        Tool::Eraser,
    ];
    fn name(self) -> &'static str {
        match self {
            Tool::Pen => "pen",
            Tool::Highlighter => "highlighter",
            Tool::Arrow => "arrow",
            Tool::Line => "line",
            Tool::Rect => "rectangle",
            Tool::Ellipse => "ellipse",
            Tool::Text => "text",
            Tool::Step => "step",
            Tool::Pixelate => "pixelate",
            Tool::Crop => "crop",
            Tool::Eraser => "eraser",
        }
    }
    fn label(self) -> &'static str {
        match self {
            Tool::Pen => "Pen (P)",
            Tool::Highlighter => "Highlighter (H)",
            Tool::Arrow => "Arrow (A)",
            Tool::Line => "Line (L)",
            Tool::Rect => "Rectangle (R)",
            Tool::Ellipse => "Ellipse (O)",
            Tool::Text => "Text (T)",
            Tool::Step => "Numbered step (N)",
            Tool::Pixelate => "Pixelate (B)",
            Tool::Crop => "Crop (C)",
            Tool::Eraser => "Eraser (E)",
        }
    }
    fn glyph(self) -> char {
        match self {
            Tool::Pen => icon::PEN,
            Tool::Highlighter => icon::HIGHLIGHT,
            Tool::Arrow => icon::ARROW,
            Tool::Line => icon::LINE,
            Tool::Rect => icon::SQUARE,
            Tool::Ellipse => icon::CIRCLE,
            Tool::Text => icon::FONT,
            Tool::Step => icon::STEP,
            Tool::Pixelate => icon::BLUR,
            Tool::Crop => icon::CROP,
            Tool::Eraser => icon::ERASE,
        }
    }
    fn key(self) -> u8 {
        match self {
            Tool::Pen => b'P',
            Tool::Highlighter => b'H',
            Tool::Arrow => b'A',
            Tool::Line => b'L',
            Tool::Rect => b'R',
            Tool::Ellipse => b'O',
            Tool::Text => b'T',
            Tool::Step => b'N',
            Tool::Pixelate => b'B',
            Tool::Crop => b'C',
            Tool::Eraser => b'E',
        }
    }
    fn from_name(name: &str) -> Tool {
        Tool::ALL.iter().copied().find(|candidate| candidate.name() == name).unwrap_or(Tool::Pen)
    }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Pen { points: Vec<Point>, color: Color, width: f32, marker: bool },
    Line { start: Point, end: Point, color: Color, width: f32, arrow: bool },
    Rect { bounds: Rect, color: Color, width: f32 },
    Ellipse { bounds: Rect, color: Color, width: f32 },
    Text { at: Point, text: String, color: Color, size: f32 },
    Step { at: Point, number: u32, color: Color, size: f32 },
    Pixelate { area: Rect },
}

#[derive(Clone, Debug)]
struct Document {
    shapes: Vec<Shape>,
    crop: Rect,
}

struct TextEdit {
    at: Point,
    text: String,
}

pub struct Editor {
    pub window: Window,
    pub state: EditorState,
}

pub struct EditorState {
    hwnd: windows::Win32::Foundation::HWND,
    scale: f32,
    size: Point,
    pub image: Arc<Image>,
    texture: Texture,
    pixelated: Option<Texture>,
    document: Document,
    undo: Vec<Document>,
    redo: Vec<Document>,
    tool: Tool,
    color: Color,
    width: f32,
    font_size: f32,
    zoom: f32,
    pan: Point,
    fit: bool,
    drawing: Option<Shape>,
    crop_drag: Option<(CropGrip, Point, Rect)>,
    pan_drag: Option<(Point, Point)>,
    typing: Option<TextEdit>,
    pub info: SnipInfo,
    pub saved: Option<PathBuf>,
    dirty_document: bool,
}

fn distance_to_segment(point: Point, start: Point, end: Point) -> f32 {
    const EPSILON: f32 = 1e-6;
    let segment = end - start;
    let length_squared = segment.x * segment.x + segment.y * segment.y;
    if length_squared <= EPSILON {
        return point.distance(start);
    }
    let fraction =
        (((point.x - start.x) * segment.x + (point.y - start.y) * segment.y) / length_squared).clamp(0.0, 1.0);
    point.distance(start + segment * fraction)
}

impl Shape {
    fn hit(&self, point: Point, tolerance: f32) -> bool {
        // a guess from the font size
        const GLYPH_WIDTH: f32 = 0.6;
        const LINE_HEIGHT: f32 = 1.4;
        match self {
            Shape::Pen { points, width, .. } => {
                points.windows(2).any(|pair| distance_to_segment(point, pair[0], pair[1]) <= tolerance + width * 0.5)
                    || points.first().is_some_and(|first| first.distance(point) <= tolerance + width)
            }
            Shape::Line { start, end, width, .. } => {
                distance_to_segment(point, *start, *end) <= tolerance + width * 0.5
            }
            Shape::Rect { bounds, width, .. } => {
                let outer = bounds.grow(tolerance + width * 0.5);
                let inner = bounds.shrink(tolerance + width * 0.5);
                outer.contains(point) && !inner.contains(point)
            }
            Shape::Ellipse { bounds, width, .. } => {
                let center = bounds.center();
                let (radius_x, radius_y) = (bounds.width() * 0.5, bounds.height() * 0.5);
                if radius_x < 1.0 || radius_y < 1.0 {
                    return false;
                }
                let normalized_squared =
                    ((point.x - center.x) / radius_x).powi(2) + ((point.y - center.y) / radius_y).powi(2);
                (normalized_squared.sqrt() - 1.0).abs() * radius_x.min(radius_y) <= tolerance + width * 0.5
            }
            Shape::Text { at, text, size, .. } => {
                rect_at(at.x, at.y, text.chars().count() as f32 * size * GLYPH_WIDTH, size * LINE_HEIGHT)
                    .grow(tolerance)
                    .contains(point)
            }
            Shape::Step { at, size, .. } => at.distance(point) <= size * 0.5 + tolerance,
            Shape::Pixelate { area } => area.contains(point),
        }
    }
}

pub fn paint(
    painter: &mut Painter,
    shapes: &[Shape],
    map: &dyn Fn(Point) -> Point,
    length_scale: f32,
    pixelated: Option<&Texture>,
) {
    const CORNER_PER_WIDTH: f32 = 0.6;
    const LIGHT: f32 = 0.6;
    const NUMBER_SIZE: f32 = 0.55;
    for shape in shapes {
        match shape {
            Shape::Pixelate { area } => {
                if let Some(pixelated) = pixelated {
                    painter.image(
                        pixelated,
                        map_rect(map, *area),
                        *area,
                        &ImageOptions { nearest: true, opaque: true, ..Default::default() },
                    );
                }
            }
            Shape::Pen { points, color, width, marker } => {
                let mapped: Vec<Point> = points.iter().map(|point| map(*point)).collect();
                if mapped.len() == 1 {
                    painter.ellipse(
                        mapped[0],
                        width * length_scale * 0.5,
                        width * length_scale * 0.5,
                        Some(*color),
                        None,
                    );
                } else {
                    let stroke_color = if *marker { color.with_alpha(MARKER_ALPHA) } else { *color };
                    painter.polyline(&mapped, width * length_scale, stroke_color, false);
                }
            }
            Shape::Line { start, end, color, width, arrow } => {
                let (from, to) = (map(*start), map(*end));
                let stroke_width = width * length_scale;
                if *arrow {
                    paint_arrow(painter, from, to, stroke_width, *color, length_scale);
                } else {
                    painter.line(from, to, stroke_width, *color);
                }
            }
            Shape::Rect { bounds, color, width } => {
                let on_screen = map_rect(map, *bounds);
                let stroke_width = width * length_scale;
                painter.shape(
                    on_screen.grow(stroke_width * 0.5),
                    stroke_width * CORNER_PER_WIDTH,
                    Color::TRANSPARENT,
                    Some((stroke_width, *color)),
                    None,
                    1.0,
                );
            }
            Shape::Ellipse { bounds, color, width } => {
                let on_screen = map_rect(map, *bounds);
                painter.ellipse(
                    on_screen.center(),
                    on_screen.width() * 0.5,
                    on_screen.height() * 0.5,
                    None,
                    Some((width * length_scale, *color)),
                );
            }
            Shape::Text { at, text, color, size } => paint_text(painter, text, map(*at), *color, *size, length_scale),
            Shape::Step { at, number, color, size } => {
                let center = map(*at);
                let radius = size * length_scale * 0.5;
                painter.ellipse(center, radius, radius, Some(*color), Some((2.0 * length_scale, Color::WHITE)));
                let ink = if color.luma() > LIGHT { Color::BLACK } else { Color::WHITE };
                let style = TextStyle::new(size * length_scale * NUMBER_SIZE).weight(weight::BOLD).center();
                painter.text(&number.to_string(), Rect::centered(center, radius * 2.0, radius * 2.0), &style, ink);
            }
        }
    }
}

fn map_rect(map: &dyn Fn(Point) -> Point, area: Rect) -> Rect {
    rect(map(area.min()).x, map(area.min()).y, map(area.max()).x, map(area.max()).y)
}

fn paint_arrow(painter: &mut Painter, from: Point, to: Point, stroke_width: f32, color: Color, length_scale: f32) {
    const MIN_LENGTH: f32 = 0.001;
    const HEAD_PER_WIDTH: f32 = 4.2;
    const MIN_HEAD: f32 = 10.0;
    const MAX_HEAD_SHARE: f32 = 0.6;
    const HEAD_HALF_WIDTH: f32 = 0.55;
    const HEAD_OUTLINE: f32 = 0.4;
    let delta = to - from;
    let length = delta.length().max(MIN_LENGTH);
    let direction = delta * (1.0 / length);
    let normal = point(-direction.y, direction.x);
    let head = (stroke_width * HEAD_PER_WIDTH).max(MIN_HEAD * length_scale).min(length * MAX_HEAD_SHARE);
    let base = to - direction * head;
    painter.line(from, base + direction * (stroke_width * 0.5), stroke_width, color);
    let triangle = [to, base + normal * (head * HEAD_HALF_WIDTH), base - normal * (head * HEAD_HALF_WIDTH)];
    if let Some(path) = painter.path(&triangle, true) {
        if let Ok(geometry) = windows::core::Interface::cast(&path) {
            painter.geometry(&geometry, Some(color), Some((stroke_width * HEAD_OUTLINE, color)));
        }
    }
}

fn paint_text(painter: &mut Painter, text: &str, position: Point, color: Color, size: f32, length_scale: f32) {
    const OUTLINE_ALPHA: f32 = 0.55;
    let style = TextStyle::new(size * length_scale).weight(weight::SEMIBOLD).font(Font::Display);
    let shadow =
        if color.luma() > 0.5 { rgba(0.0, 0.0, 0.0, OUTLINE_ALPHA) } else { rgba(1.0, 1.0, 1.0, OUTLINE_ALPHA) };
    for (offset_x, offset_y) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
        painter.text_at(
            text,
            point(position.x + offset_x * length_scale.max(0.5), position.y + offset_y * length_scale.max(0.5)),
            &style,
            shadow,
        );
    }
    painter.text_at(text, position, &style, color);
}

#[derive(Clone, Copy)]
struct Fit {
    all_actions: bool,
    slider: bool,
    all_colors: bool,
    slider_width: f32,
}

impl Fit {
    fn new(bar: Rect, first_x: f32, copy_width: f32) -> Fit {
        const AIR: f32 = 16.0;
        let left = first_x - bar.x0 + Tool::ALL.len() as f32 * BUTTON + SEPARATOR_GAP + GROUP_GAP;
        let right = theme::EDGE + copy_width + GROUP_GAP + SEPARATOR_GAP + 2.0 * BUTTON;
        let room = bar.width() - left - right - AIR;
        // the swatches and the rainbow dot
        let colors_width = (PALETTE.len() + 1) as f32 * SWATCH;
        let actions_width = ACTIONS.len() as f32 * BUTTON;
        let levels = [(true, true, true), (false, true, true), (false, false, true), (false, false, false)];
        let (all_actions, slider, all_colors) = levels
            .into_iter()
            .find(|(with_actions, with_slider, with_colors)| {
                let stroke = if *with_slider { DOT_WIDTH + SLIDER_MIN_WIDTH } else { BUTTON };
                let need = if *with_actions { actions_width } else { BUTTON }
                    + stroke
                    + if *with_colors { colors_width } else { BUTTON };
                need <= room
            })
            .unwrap_or((false, false, false));
        let slider_width = {
            let others =
                if all_actions { actions_width } else { BUTTON } + if all_colors { colors_width } else { BUTTON };
            (room - others - DOT_WIDTH).clamp(SLIDER_MIN_WIDTH, SLIDER_MAX_WIDTH)
        };
        Fit { all_actions, slider, all_colors, slider_width }
    }
}

fn slot_at(x: f32, y: f32, width: f32) -> Rect {
    rect_at(x, y, width, BUTTON)
}

fn separator(ui: &mut Ui, x: f32, y: f32) {
    const LINE_LEFT: f32 = (SEPARATOR_GAP - 1.0) * 0.5;
    const LINE_RIGHT: f32 = LINE_LEFT + 1.0;
    const INSET: f32 = 8.0;
    let divider = ui.theme.divider;
    ui.painter.fill(rect(x + LINE_LEFT, y + INSET, x + LINE_RIGHT, y + BUTTON - INSET), divider);
}

fn draw_crop(ui: &mut Ui, crop_rect: Rect, picture: Rect) {
    const THIRDS: [f32; 2] = [1.0 / 3.0, 2.0 / 3.0];
    const THIRDS_ALPHA: f32 = 0.3;
    const GRIP: f32 = 12.0;
    const GRIP_RADIUS: f32 = 3.0;
    const GRIP_EDGE_ALPHA: f32 = 0.4;
    let shade = rgba(0.0, 0.0, 0.0, 0.5);
    ui.painter.fill(rect(picture.x0, picture.y0, picture.x1, crop_rect.y0), shade);
    ui.painter.fill(rect(picture.x0, crop_rect.y1, picture.x1, picture.y1), shade);
    ui.painter.fill(rect(picture.x0, crop_rect.y0, crop_rect.x0, crop_rect.y1), shade);
    ui.painter.fill(rect(crop_rect.x1, crop_rect.y0, picture.x1, crop_rect.y1), shade);
    ui.painter.shape(crop_rect, 0.0, Color::TRANSPARENT, Some((2.0, Color::WHITE)), None, 1.0);
    for third in THIRDS {
        ui.painter.fill(
            rect(
                crop_rect.x0 + crop_rect.width() * third,
                crop_rect.y0,
                crop_rect.x0 + crop_rect.width() * third + 1.0,
                crop_rect.y1,
            ),
            Color::WHITE.alpha(THIRDS_ALPHA),
        );
        ui.painter.fill(
            rect(
                crop_rect.x0,
                crop_rect.y0 + crop_rect.height() * third,
                crop_rect.x1,
                crop_rect.y0 + crop_rect.height() * third + 1.0,
            ),
            Color::WHITE.alpha(THIRDS_ALPHA),
        );
    }
    for (corner_x, corner_y) in [
        (crop_rect.x0, crop_rect.y0),
        (crop_rect.x1, crop_rect.y0),
        (crop_rect.x0, crop_rect.y1),
        (crop_rect.x1, crop_rect.y1),
    ] {
        ui.painter.shape(
            Rect::centered(point(corner_x, corner_y), GRIP, GRIP),
            GRIP_RADIUS,
            Color::WHITE,
            Some((1.0, rgba(0.0, 0.0, 0.0, GRIP_EDGE_ALPHA))),
            None,
            1.0,
        );
    }
}

impl Editor {
    #[cfg(feature = "preview")]
    pub fn open_more_colors(&mut self) {
        self.window.ui.popup = Some(self.state.more_colors());
        self.window.dirty = true;
    }

    pub fn new(
        context: &Context,
        image: Arc<Image>,
        info: SnipInfo,
        saved: Option<PathBuf>,
        placement: RECT,
    ) -> Option<Editor> {
        const MIN_WIDTH: f32 = 780.0;
        const MIN_HEIGHT: f32 = 480.0;
        let options = WindowOptions {
            title: "RustSnip editor".into(),
            style: Style::Frame,
            rect: placement,
            topmost: false,
            min_dips: (MIN_WIDTH, MIN_HEIGHT),
            exclude_from_capture: true,
        };
        let mut window = Window::new(options).ok()?;
        window.frozen_backdrop = !context.settings.glass_live;
        let graphics = graphics();
        let texture = Texture::from_pixels(
            &graphics,
            image.width,
            image.height,
            &image.pixels,
            image.width * BYTES_PER_PIXEL as u32,
            true,
        )
        .ok()?;
        let crop = rect(0.0, 0.0, image.width as f32, image.height as f32);
        let hwnd = window.hwnd;
        let scale = window.scale;
        let size = window.size_dips();
        let state = EditorState {
            hwnd,
            scale,
            size,
            texture,
            pixelated: None,
            document: Document { shapes: Vec::new(), crop },
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::from_name(&context.settings.editor_tool),
            color: Color::from_hex(&context.settings.editor_color).unwrap_or(hex(0xFF4D4D)),
            width: context.settings.editor_width,
            font_size: context.settings.editor_font_size,
            zoom: 1.0,
            pan: point(0.0, 0.0),
            fit: true,
            drawing: None,
            crop_drag: None,
            pan_drag: None,
            typing: None,
            image,
            info,
            saved,
            dirty_document: false,
        };
        Some(Editor { window, state })
    }

    pub fn handle(&mut self, event: &Event) {
        self.window.handle(event);
    }

    pub fn render(&mut self, context: &mut Context) {
        let theme = context.theme.clone();
        if !self.window.moving {
            self.window.refresh_backdrop(false, context.settings.glass_refresh());
        }
        let maximized = self.window.maximized();
        let focused = self.window.input.focused;
        self.state.scale = self.window.scale;
        self.state.size = self.window.size_dips();
        let mut chrome_out = None;
        let mut actions: Vec<Action> = Vec::new();
        let state = &mut self.state;
        self.window.frame(&theme, |ui| {
            let chrome = frame::chrome(ui, "Edit snip", icon::EDIT, maximized, focused);
            state.draw(ui, context, &mut actions);
            chrome_out = Some(chrome);
        });
        if let Some(chrome) = chrome_out {
            if chrome.close {
                actions.push(Action::Close);
            }
            if chrome.minimize {
                self.window.minimize();
            }
            if chrome.maximize {
                self.window.toggle_maximize();
            }
        }
        for action in actions {
            self.state.apply(action, context);
        }
    }
}

impl EditorState {
    fn push_undo(&mut self) {
        self.undo.push(self.document.clone());
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty_document = true;
    }

    fn pixelated_texture(&mut self) -> Option<&Texture> {
        const BLOCKS_ALONG: u32 = 90;
        const MIN_BLOCK: u32 = 8;
        if self.pixelated.is_none() {
            let mut image = (*self.image).clone();
            let block = (image.width.max(image.height) / BLOCKS_ALONG).max(MIN_BLOCK);
            image.pixelate_region(rect(0.0, 0.0, image.width as f32, image.height as f32), block);
            self.pixelated = Texture::from_pixels(
                &graphics(),
                image.width,
                image.height,
                &image.pixels,
                image.width * BYTES_PER_PIXEL as u32,
                false,
            )
            .ok();
        }
        self.pixelated.as_ref()
    }

    pub fn export(&mut self) -> Option<Image> {
        self.commit_text();
        let crop = self.document.crop.round();
        let (width, height) = (crop.width().max(1.0) as u32, crop.height().max(1.0) as u32);
        let graphics = graphics();
        let has_pixelated = self.document.shapes.iter().any(|shape| matches!(shape, Shape::Pixelate { .. }));
        if has_pixelated {
            self.pixelated_texture();
        }
        let out = Texture::new(&graphics, width, height, false, true).ok()?;
        let target = out.target(&graphics).ok()?;
        let mut painter = Painter::new(&graphics, target, 1.0);
        painter.clear(Color::TRANSPARENT);
        painter.image(
            &self.texture,
            rect(0.0, 0.0, width as f32, height as f32),
            crop,
            &ImageOptions { nearest: true, ..Default::default() },
        );
        let origin = crop.min();
        let map = move |point: Point| point - origin;
        paint(&mut painter, &self.document.shapes, &map, 1.0, self.pixelated.as_ref());
        painter.finish();
        let pixels = out.read(&graphics).ok()?;
        Some(Image { width, height, pixels })
    }

    fn commit_text(&mut self) {
        if let Some(typing) = self.typing.take() {
            if !typing.text.trim().is_empty() {
                self.push_undo();
                self.document.shapes.push(Shape::Text {
                    at: typing.at,
                    text: typing.text,
                    color: self.color,
                    size: self.font_size,
                });
            }
        }
    }

    fn apply(&mut self, action: Action, context: &mut Context) {
        match action {
            Action::Copy | Action::Save | Action::SaveAs | Action::Pin | Action::Text | Action::External => {
                let Some(image) = self.export() else { return };
                let image = Arc::new(image);
                let mut info = self.info.clone();
                info.width = image.width;
                info.height = image.height;
                match action {
                    Action::Copy => {
                        context.commands.push(Command::Copy { image, note: true });
                        if context.settings.editor_close_on_copy {
                            context.commands.push(Command::CloseEditor(self.hwnd));
                        }
                    }
                    Action::Save => match &self.saved {
                        Some(path) => context.commands.push(Command::SaveTo { image, path: path.clone() }),
                        None => context.commands.push(Command::SaveAs { image, info }),
                    },
                    Action::SaveAs => context.commands.push(Command::SaveAs { image, info }),
                    Action::Pin => context.commands.push(Command::Pin { image, at: None }),
                    Action::Text => context.commands.push(Command::Ocr { image, id: None }),
                    _ => context.commands.push(Command::OpenExternal { image }),
                }
                self.dirty_document = false;
            }
            Action::Close => context.commands.push(Command::CloseEditor(self.hwnd)),
        }
    }

    fn view_map(&self, canvas: Rect) -> (Point, f32) {
        let crop = if self.tool == Tool::Crop { self.full() } else { self.document.crop };
        let scale = self.scale;
        let zoom = if self.fit {
            let zoom_x = (canvas.width() - 2.0 * FIT_MARGIN) / (crop.width() / scale);
            let zoom_y = (canvas.height() - 2.0 * FIT_MARGIN) / (crop.height() / scale);
            zoom_x.min(zoom_y).min(1.0)
        } else {
            self.zoom
        };
        // at zoom 1 one image pixel is one screen pixel
        let image_scale = zoom / scale;
        let size = point(crop.width() * image_scale, crop.height() * image_scale);
        let origin = canvas.center() - size * 0.5 + if self.fit { point(0.0, 0.0) } else { self.pan };
        (origin - crop.min() * image_scale, image_scale)
    }

    fn draw(&mut self, ui: &mut Ui, context: &mut Context, actions: &mut Vec<Action>) {
        let body = frame::body(ui);
        let bar = rect(body.x0, body.y0, body.x1, body.y0 + TOOLBAR_HEIGHT);
        let canvas = rect(body.x0, bar.y1, body.x1, body.y1);
        let (origin, image_scale) = self.view_map(canvas);
        let canvas_response = self.draw_canvas(ui, canvas, origin, image_scale);

        let mouse = ui.mouse();
        let image_mouse = (mouse - origin) * (1.0 / image_scale);
        if canvas_response.hovered {
            ui.set_cursor(match self.tool {
                Tool::Text => Cursor::IBeam,
                Tool::Eraser => Cursor::Hand,
                Tool::Crop => Cursor::Cross,
                _ => Cursor::Cross,
            });
        }
        let space_pan = ui.input.down[2];
        self.pan_and_zoom(ui, canvas, (mouse, image_mouse), image_scale, space_pan);
        if canvas_response.pressed && !space_pan {
            self.start_mark(image_mouse, image_scale);
        }
        if canvas_response.held {
            self.drag_mark(image_mouse, image_scale, ui.input.modifiers.shift);
        }
        if ui.input.released[0] {
            self.finish_mark(image_scale);
        }
        self.keys(ui.input, canvas, context, actions);
        self.zoom_pill(ui, canvas);
        self.toolbar(ui, bar, context, actions);
    }

    fn full(&self) -> Rect {
        rect(0.0, 0.0, self.image.width as f32, self.image.height as f32)
    }

    fn draw_canvas(&mut self, ui: &mut Ui, canvas: Rect, origin: Point, image_scale: f32) -> Response {
        const SHADOW_OPACITY: f32 = 0.45;
        const SHADOW_OFFSET: f32 = 6.0;
        const SHADOW_SOFTNESS: f32 = 26.0;
        const CARET_BLINK_MILLISECONDS: u64 = 500;
        let theme = ui.theme;
        let to_screen = |point: Point| origin + point * image_scale;
        ui.painter.fill(canvas, theme.content_wash);
        let canvas_response = ui.interact(id("canvas"), canvas);
        ui.push_clip(canvas);
        let shown = if self.tool == Tool::Crop { self.full() } else { self.document.crop };
        let picture = map_rect(&to_screen, shown);
        ui.painter.shape(
            picture,
            2.0,
            Color::TRANSPARENT,
            None,
            Some(Shadow::new(SHADOW_OPACITY, SHADOW_OFFSET, SHADOW_SOFTNESS)),
            1.0,
        );
        let nearest = image_scale * self.scale >= 2.0;
        ui.painter.image(&self.texture, picture, shown, &ImageOptions { nearest, ..Default::default() });
        let has_pixelated =
            self.document.shapes.iter().chain(self.drawing.iter()).any(|shape| matches!(shape, Shape::Pixelate { .. }));
        if has_pixelated {
            self.pixelated_texture();
        }
        paint(&mut ui.painter, &self.document.shapes, &to_screen, image_scale, self.pixelated.as_ref());
        if let Some(drawing) = &self.drawing {
            paint(&mut ui.painter, std::slice::from_ref(drawing), &to_screen, image_scale, self.pixelated.as_ref());
        }
        if let Some(typing) = &self.typing {
            let shape = Shape::Text {
                at: typing.at,
                text: format!("{}|", typing.text),
                color: self.color,
                size: self.font_size,
            };
            paint(&mut ui.painter, std::slice::from_ref(&shape), &to_screen, image_scale, None);
            ui.wake_in(Duration::from_millis(CARET_BLINK_MILLISECONDS));
        }
        if self.tool == Tool::Crop {
            draw_crop(ui, map_rect(&to_screen, self.document.crop), picture);
        }
        ui.pop_clip();
        canvas_response
    }

    fn pan_and_zoom(
        &mut self,
        ui: &mut Ui,
        canvas: Rect,
        (mouse, image_mouse): (Point, Point),
        image_scale: f32,
        space_pan: bool,
    ) {
        if ui.input.pressed[2] && ui.mouse_in(canvas) {
            self.pan_drag = Some((mouse, self.pan));
            if self.fit {
                self.fit = false;
                self.zoom = image_scale * self.scale;
                self.pan = point(0.0, 0.0);
            }
        }
        if let Some((from, start)) = self.pan_drag {
            if space_pan {
                self.pan = start + (mouse - from);
                ui.set_cursor(Cursor::Move);
            } else {
                self.pan_drag = None;
            }
        }
        let wheel = ui.wheel();
        if wheel != 0.0 && ui.mouse_in(canvas) {
            ui.take_wheel();
            if ui.input.modifiers.ctrl {
                let old = image_scale * self.scale;
                let new = (old * WHEEL_ZOOM_STEP.powf(wheel)).clamp(MIN_ZOOM, MAX_ZOOM);
                let anchor = image_mouse;
                self.fit = false;
                self.zoom = new;
                let (zoomed_origin, zoomed_scale) = self.view_map(canvas);
                let moved = zoomed_origin + anchor * zoomed_scale;
                self.pan = self.pan + (mouse - moved);
            } else if !self.fit {
                self.pan.y += wheel * WHEEL_SCROLL;
            }
        }
    }

    fn start_mark(&mut self, image_mouse: Point, image_scale: f32) {
        const STEP_PER_FONT: f32 = 1.3;
        const MIN_STEP: f32 = 24.0;
        let tolerance = HIT_TOLERANCE / image_scale;
        if self.typing.is_some() && self.tool != Tool::Text {
            self.commit_text();
        }
        let width = self.width;
        let color = self.color;
        match self.tool {
            Tool::Pen | Tool::Highlighter => {
                let marker = self.tool == Tool::Highlighter;
                let width = if marker { width * MARKER_WIDTH } else { width };
                self.drawing = Some(Shape::Pen {
                    points: vec![image_mouse],
                    color: if marker && color == hex(PALETTE[0]) { hex(0xFFD60A) } else { color },
                    width,
                    marker,
                });
            }
            Tool::Arrow | Tool::Line => {
                self.drawing = Some(Shape::Line {
                    start: image_mouse,
                    end: image_mouse,
                    color,
                    width,
                    arrow: self.tool == Tool::Arrow,
                })
            }
            Tool::Rect => {
                self.drawing = Some(Shape::Rect {
                    bounds: rect(image_mouse.x, image_mouse.y, image_mouse.x, image_mouse.y),
                    color,
                    width,
                })
            }
            Tool::Ellipse => {
                self.drawing = Some(Shape::Ellipse {
                    bounds: rect(image_mouse.x, image_mouse.y, image_mouse.x, image_mouse.y),
                    color,
                    width,
                })
            }
            Tool::Pixelate => {
                self.drawing =
                    Some(Shape::Pixelate { area: rect(image_mouse.x, image_mouse.y, image_mouse.x, image_mouse.y) })
            }
            Tool::Text => {
                self.commit_text();
                self.typing = Some(TextEdit { at: image_mouse, text: String::new() });
            }
            Tool::Step => {
                let number =
                    self.document.shapes.iter().filter(|shape| matches!(shape, Shape::Step { .. })).count() as u32 + 1;
                self.push_undo();
                let size = (self.font_size * STEP_PER_FONT).max(MIN_STEP);
                self.document.shapes.push(Shape::Step { at: image_mouse, number, color, size });
            }
            Tool::Eraser => {
                if let Some(i) = self.document.shapes.iter().rposition(|shape| shape.hit(image_mouse, tolerance)) {
                    self.push_undo();
                    self.document.shapes.remove(i);
                }
            }
            Tool::Crop => {
                let crop = self.document.crop;
                let grip = CropGrip::at(crop, image_mouse, CROP_REACH / image_scale);
                self.push_undo();
                self.crop_drag = Some((grip, image_mouse, crop));
            }
        }
    }

    fn drag_mark(&mut self, image_mouse: Point, image_scale: f32, shift: bool) {
        if let Some(drawing) = self.drawing.as_mut() {
            match drawing {
                Shape::Pen { points, .. } => {
                    if points.last().is_some_and(|last| last.distance(image_mouse) * image_scale >= PEN_STEP) {
                        points.push(image_mouse);
                    }
                }
                Shape::Line { start, end, .. } => {
                    *end = image_mouse;
                    if shift {
                        let delta = image_mouse - *start;
                        let angle = (delta.y.atan2(delta.x) / std::f32::consts::FRAC_PI_4).round()
                            * std::f32::consts::FRAC_PI_4;
                        let length = delta.length();
                        *end = *start + point(angle.cos(), angle.sin()) * length;
                    }
                }
                Shape::Rect { bounds, .. } | Shape::Ellipse { bounds, .. } | Shape::Pixelate { area: bounds } => {
                    let mut corner = image_mouse;
                    if shift {
                        let side = (corner.x - bounds.x0).abs().max((corner.y - bounds.y0).abs());
                        corner = point(
                            bounds.x0 + side * (corner.x - bounds.x0).signum(),
                            bounds.y0 + side * (corner.y - bounds.y0).signum(),
                        );
                    }
                    bounds.x1 = corner.x;
                    bounds.y1 = corner.y;
                }
                _ => {}
            }
        }
        if let Some((grip, from, original)) = self.crop_drag {
            self.document.crop = grip.drag(original, from, image_mouse).intersect(&self.full()).round();
            if self.document.crop.width() < MIN_CROP || self.document.crop.height() < MIN_CROP {
                self.document.crop = original;
            }
        }
    }

    fn finish_mark(&mut self, image_scale: f32) {
        if let Some(mut drawing) = self.drawing.take() {
            let keep = match &mut drawing {
                Shape::Pen { .. } => true,
                Shape::Line { start, end, .. } => start.distance(*end) * image_scale >= MIN_SHAPE,
                Shape::Rect { bounds, .. } | Shape::Ellipse { bounds, .. } | Shape::Pixelate { area: bounds } => {
                    *bounds = bounds.normalized();
                    bounds.width() * image_scale >= MIN_SHAPE && bounds.height() * image_scale >= MIN_SHAPE
                }
                _ => true,
            };
            if keep {
                self.push_undo();
                self.document.shapes.push(drawing);
            }
        }
        self.crop_drag = None;
    }

    fn keys(&mut self, input: &Input, canvas: Rect, context: &mut Context, actions: &mut Vec<Action>) {
        if let Some(typing) = self.typing.as_mut() {
            for character in &input.chars {
                if !character.is_control() {
                    typing.text.push(*character);
                }
            }
        }
        let keys = input.keys.clone();
        for key in keys {
            let ctrl = key.modifiers.ctrl;
            if let Some(typing) = self.typing.as_mut() {
                match VIRTUAL_KEY(key.virtual_key) {
                    VK_BACK => {
                        typing.text.pop();
                    }
                    VK_RETURN | VK_ESCAPE => self.commit_text(),
                    _ => {}
                }
                continue;
            }
            match VIRTUAL_KEY(key.virtual_key) {
                _ if ctrl && key.virtual_key == b'Z' as u16 && !key.modifiers.shift => self.undo_step(),
                _ if ctrl
                    && (key.virtual_key == b'Y' as u16 || (key.virtual_key == b'Z' as u16 && key.modifiers.shift)) =>
                {
                    self.redo_step()
                }
                _ if ctrl && key.virtual_key == b'C' as u16 => actions.push(Action::Copy),
                _ if ctrl && key.virtual_key == b'S' as u16 && key.modifiers.shift => actions.push(Action::SaveAs),
                _ if ctrl && key.virtual_key == b'S' as u16 => actions.push(Action::Save),
                _ if ctrl && (key.virtual_key == b'0' as u16) => self.fit = true,
                _ if ctrl && (key.virtual_key == VK_OEM_PLUS.0 || key.virtual_key == VK_ADD.0) => {
                    self.zoom_by(ZOOM_STEP, canvas)
                }
                _ if ctrl && (key.virtual_key == VK_OEM_MINUS.0 || key.virtual_key == VK_SUBTRACT.0) => {
                    self.zoom_by(1.0 / ZOOM_STEP, canvas)
                }
                _ if ctrl && (key.virtual_key == b'1' as u16) => {
                    self.fit = false;
                    self.zoom = 1.0;
                    self.pan = point(0.0, 0.0);
                }
                VK_ESCAPE if self.tool == Tool::Crop => self.set_tool(Tool::Pen, context),
                VK_RETURN if self.tool == Tool::Crop => self.set_tool(Tool::Pen, context),
                VK_DELETE => {
                    if !self.document.shapes.is_empty() {
                        self.push_undo();
                        self.document.shapes.pop();
                    }
                }
                _ if !ctrl && !key.modifiers.alt => {
                    if let Some(tool) = Tool::ALL.iter().find(|candidate| candidate.key() as u16 == key.virtual_key) {
                        self.set_tool(*tool, context);
                    }
                }
                _ => {}
            }
        }
    }

    fn set_tool(&mut self, tool: Tool, context: &mut Context) {
        self.commit_text();
        self.tool = tool;
        if context.settings.editor_tool != tool.name() && tool != Tool::Crop && tool != Tool::Eraser {
            context.settings.editor_tool = tool.name().into();
            context.settings_changed = true;
        }
    }

    fn undo_step(&mut self) {
        self.commit_text();
        if let Some(document) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.document, document));
        }
    }

    fn redo_step(&mut self) {
        if let Some(document) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.document, document));
        }
    }

    fn set_color(&mut self, color: Color, context: &mut Context) {
        self.color = color;
        context.settings.editor_color = color.to_hex();
        context.settings_changed = true;
    }

    fn set_width(&mut self, width: f32, context: &mut Context) {
        const FONT_PER_WIDTH: f32 = 6.0;
        const MIN_FONT: f32 = 12.0;
        const MAX_FONT: f32 = 96.0;
        self.width = width;
        self.font_size = (width * FONT_PER_WIDTH).clamp(MIN_FONT, MAX_FONT);
        context.settings.editor_width = width;
        context.settings_changed = true;
    }

    fn zoom_by(&mut self, factor: f32, canvas: Rect) {
        let (origin, image_scale) = self.view_map(canvas);
        let mid = (canvas.center() - origin) * (1.0 / image_scale);
        self.fit = false;
        self.zoom = (image_scale * self.scale * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let (zoomed_origin, zoomed_scale) = self.view_map(canvas);
        self.pan = self.pan + (canvas.center() - (zoomed_origin + mid * zoomed_scale));
    }

    fn stroke_dot(&self, ui: &mut Ui, center: Point) {
        const RING: f32 = 20.0;
        const MIN_DOT: f32 = 4.0;
        const MAX_DOT: f32 = 16.0;
        let theme = ui.theme;
        ui.painter.shape(
            Rect::centered(center, RING, RING),
            RING * 0.5,
            Color::TRANSPARENT,
            Some((1.0, theme.text3)),
            None,
            1.0,
        );
        let diameter = (MIN_DOT + self.width * 0.5).clamp(MIN_DOT, MAX_DOT);
        ui.painter.shape(Rect::centered(center, diameter, diameter), diameter * 0.5, self.color, None, None, 1.0);
    }

    fn toolbar(&mut self, ui: &mut Ui, bar: Rect, context: &mut Context, actions: &mut Vec<Action>) {
        const COPY_PADDING: f32 = 56.0;
        let theme = ui.theme;
        ui.painter.fill(rect(bar.x0, bar.y1 - 1.0, bar.x1, bar.y1), theme.divider);
        let y = bar.y0 + ((TOOLBAR_HEIGHT - BUTTON) * 0.5).round();
        let copy_width = ui.text_size("Copy", &theme::BODY).x + COPY_PADDING;
        let first_x = bar.x0 + theme::EDGE - (BUTTON - widgets::GLYPH) * 0.5;
        let fit = Fit::new(bar, first_x, copy_width);
        let mut x = self.tool_buttons(ui, first_x, y, context);
        separator(ui, x, y);
        x += SEPARATOR_GAP;
        match color_picker::take(self.more_colors()) {
            Some(Picked::Color(color)) => self.set_color(color, context),
            Some(Picked::FromScreen) => context.commands.push(Command::PickColorFromScreen(self.more_colors())),
            None => {}
        }
        x = if fit.all_colors { self.swatches(ui, x, y, context) } else { self.color_menu(ui, x, y, context) };
        x += GROUP_GAP;
        self.stroke_picker(ui, x, y, fit, context);
        self.action_buttons(ui, bar, y, copy_width, fit.all_actions, actions);
    }

    fn tool_buttons(&mut self, ui: &mut Ui, mut x: f32, y: f32, context: &mut Context) -> f32 {
        let theme = ui.theme;
        let selected = Tool::ALL.iter().position(|candidate| *candidate == self.tool).unwrap_or(0);
        ui.lens(
            id("tool-lens"),
            Some((selected as u64, slot_at(x + selected as f32 * BUTTON, y, BUTTON))),
            theme::CONTROL_RADIUS,
            &theme.pane,
        );
        for (i, tool) in Tool::ALL.iter().enumerate() {
            let slot = slot_at(x, y, BUTTON);
            let response = ui.interact(sub(id("tool"), i), slot);
            let hover = ui.hover_amount(&response);
            let on = *tool == self.tool;
            if !on {
                ui.painter.shape(slot, theme::CONTROL_RADIUS, theme.fill_hover.alpha(hover), None, None, 1.0);
            }
            ui.painter.icon(
                tool.glyph(),
                slot.center(),
                widgets::GLYPH,
                if on { theme.text } else { theme.text2.lerp(theme.text, hover) },
            );
            ui.tooltip(&response, tool.label());
            if response.clicked {
                self.set_tool(*tool, context);
            }
            x += BUTTON;
        }
        x
    }

    /// one per editor, so a color from the screen finds its way back
    fn more_colors(&self) -> Id {
        sub(id("more-colors"), self.hwnd.0 as usize)
    }

    fn swatches(&mut self, ui: &mut Ui, mut x: f32, y: f32, context: &mut Context) -> f32 {
        const HIT: f32 = 24.0;
        const DOT: f32 = 18.0;
        const RING: f32 = 26.0;
        const RING_WIDTH: f32 = 2.0;
        let theme = ui.theme;
        for (i, code) in PALETTE.iter().enumerate() {
            let color = hex(*code);
            let slot = Rect::centered(slot_at(x, y, SWATCH).center(), HIT, HIT);
            let response = ui.interact(sub(id("color"), i), slot);
            let hover = ui.hover_amount(&response);
            let on = self.color.to_hex() == color.to_hex();
            let on_amount = ui.spring(sub(id("color"), i), spring_slot::ON, if on { 1.0 } else { 0.0 }, speed::QUICK);
            let size = DOT + 2.0 * hover + 2.0 * on_amount;
            ui.painter.shape(
                Rect::centered(slot.center(), size, size),
                size * 0.5,
                color,
                Some((1.0, theme.stroke)),
                None,
                1.0,
            );
            if on_amount > VISIBLE {
                ui.painter.shape(
                    Rect::centered(slot.center(), RING, RING),
                    RING * 0.5,
                    Color::TRANSPARENT,
                    Some((RING_WIDTH, theme.text.alpha(on_amount))),
                    None,
                    1.0,
                );
            }
            ui.tooltip(&response, COLOR_NAMES[i]);
            if response.clicked {
                self.set_color(color, context);
            }
            x += SWATCH;
        }
        let more = self.more_colors();
        let custom = !PALETTE.iter().any(|code| hex(*code).to_hex() == self.color.to_hex());
        let custom_amount = ui.spring(more, spring_slot::ON, if custom { 1.0 } else { 0.0 }, speed::QUICK);
        let ring = (custom_amount > VISIBLE).then(|| Ring {
            gap: (RING - DOT) * 0.5,
            width: RING_WIDTH,
            color: theme.text.alpha(custom_amount),
        });
        let slot = Rect::centered(slot_at(x, y, SWATCH).center(), HIT, HIT);
        color_picker::more_colors(ui, more, slot, DOT, ring, self.color);
        x + SWATCH
    }

    fn color_menu(&mut self, ui: &mut Ui, x: f32, y: f32, context: &mut Context) -> f32 {
        const DOT: f32 = 20.0;
        const MENU_WIDTH: f32 = 180.0;
        let theme = ui.theme;
        let color_menu = id("color-menu");
        let slot = slot_at(x, y, BUTTON);
        match ui.take_pick(color_menu) {
            Some(i) if i < PALETTE.len() => self.set_color(hex(PALETTE[i]), context),
            Some(_) => color_picker::open(ui, self.more_colors(), self.color),
            None => {}
        }
        let response = ui.interact(color_menu, slot);
        let hover = ui.hover_amount(&response);
        ui.painter.shape(slot, theme::CONTROL_RADIUS, theme.fill_hover.alpha(hover), None, None, 1.0);
        ui.painter.shape(
            Rect::centered(slot.center(), DOT, DOT),
            DOT * 0.5,
            self.color,
            Some((1.0, theme.stroke)),
            None,
            1.0,
        );
        ui.tooltip(&response, "Color");
        if response.clicked {
            widgets::open_menu(ui, color_menu);
        }
        let current = self.color.to_hex();
        let items = PALETTE
            .iter()
            .zip(COLOR_NAMES)
            .map(|(code, name)| MenuItem::new(name).swatch(hex(*code)).checked(hex(*code).to_hex() == current))
            .chain([MenuItem::new("More colors")
                .separator()
                .checked(!PALETTE.iter().any(|code| hex(*code).to_hex() == current))])
            .collect();
        widgets::menu(ui, color_menu, slot, MENU_WIDTH, items);
        color_picker::popover(ui, self.more_colors(), slot, self.color);
        x + BUTTON
    }

    fn stroke_picker(&mut self, ui: &mut Ui, x: f32, y: f32, fit: Fit, context: &mut Context) {
        const MENU_WIDTH: f32 = 140.0;
        let theme = ui.theme;
        if fit.slider {
            self.stroke_dot(ui, slot_at(x, y, DOT_WIDTH).center());
            let mut width = self.width;
            if widgets::slider(
                ui,
                id("width"),
                rect(x + DOT_WIDTH, y, x + DOT_WIDTH + fit.slider_width, y + BUTTON),
                &mut width,
                WIDTH_RANGE,
                WIDTH_STEP,
            ) {
                self.set_width(width, context);
            }
        } else {
            let width_menu = id("width-menu");
            if let Some(i) = ui.take_pick(width_menu) {
                self.set_width(WIDTHS[i], context);
            }
            let slot = slot_at(x, y, BUTTON);
            let response = ui.interact(width_menu, slot);
            let hover = ui.hover_amount(&response);
            ui.painter.shape(slot, theme::CONTROL_RADIUS, theme.fill_hover.alpha(hover), None, None, 1.0);
            self.stroke_dot(ui, slot.center());
            ui.tooltip(&response, "Line width");
            if response.clicked {
                widgets::open_menu(ui, width_menu);
            }
            let items = WIDTHS
                .iter()
                .map(|width| MenuItem::new(format!("{width:.0} px")).checked((self.width - width).abs() < 0.5))
                .collect();
            widgets::menu(ui, width_menu, slot, MENU_WIDTH, items);
        }
    }

    fn action_buttons(
        &mut self,
        ui: &mut Ui,
        bar: Rect,
        y: f32,
        copy_width: f32,
        all_actions: bool,
        actions: &mut Vec<Action>,
    ) {
        const MENU_WIDTH: f32 = 240.0;
        let theme = ui.theme;
        let mut right_edge = bar.x1 - theme::EDGE;
        let mut take = |width: f32| {
            right_edge -= width;
            right_edge
        };
        let copy_slot = slot_at(take(copy_width), y, copy_width);
        if widgets::button(ui, id("copy"), copy_slot, "Copy", Some(icon::COPY), Kind::Accent).clicked {
            actions.push(Action::Copy);
        }
        take(GROUP_GAP);
        if all_actions {
            for (i, (glyph, label, hint, action)) in ACTIONS.iter().enumerate().rev() {
                let slot = slot_at(take(BUTTON), y, BUTTON);
                let tip = if hint.is_empty() { label.to_string() } else { format!("{label} ({hint})") };
                if widgets::icon_button(ui, sub(id("action"), i), slot, *glyph, &tip).clicked {
                    actions.push(*action);
                }
            }
        } else {
            let more_menu = id("more");
            if let Some(i) = ui.take_pick(more_menu) {
                actions.push(ACTIONS[i].3);
            }
            let slot = slot_at(take(BUTTON), y, BUTTON);
            if widgets::icon_button(ui, more_menu, slot, icon::MORE, "More").clicked {
                widgets::open_menu(ui, more_menu);
            }
            let items =
                ACTIONS.iter().map(|(glyph, label, hint, _)| MenuItem::new(*label).glyph(*glyph).hint(*hint)).collect();
            widgets::menu(ui, more_menu, slot, MENU_WIDTH, items);
        }
        let separator_x = take(SEPARATOR_GAP);
        separator(ui, separator_x, y);
        let can_redo = !self.redo.is_empty();
        let redo_slot = slot_at(take(BUTTON), y, BUTTON);
        let dim = |on: bool| if on { None } else { Some(theme.text3) };
        if widgets::icon_button_styled(
            ui,
            id("redo"),
            redo_slot,
            icon::REDO,
            "Redo (Ctrl+Y)",
            false,
            dim(can_redo),
            theme::CONTROL_RADIUS,
        )
        .clicked
            && can_redo
        {
            self.redo_step();
        }
        let can_undo = !self.undo.is_empty();
        let undo_slot = slot_at(take(BUTTON), y, BUTTON);
        if widgets::icon_button_styled(
            ui,
            id("undo"),
            undo_slot,
            icon::UNDO,
            "Undo (Ctrl+Z)",
            false,
            dim(can_undo),
            theme::CONTROL_RADIUS,
        )
        .clicked
            && can_undo
        {
            self.undo_step();
        }
    }

    fn zoom_pill(&mut self, ui: &mut Ui, canvas: Rect) {
        let theme = ui.theme;
        const PILL_HEIGHT: f32 = 32.0;
        const PILL_BUTTON: f32 = PILL_HEIGHT - 4.0;
        const LABEL_WIDTH: f32 = 52.0;
        const MARGIN: f32 = 12.0;
        let width = 2.0 + PILL_BUTTON + LABEL_WIDTH + PILL_BUTTON + 2.0;
        let pill = rect_at(canvas.x1 - MARGIN - width, canvas.y1 - MARGIN - PILL_HEIGHT, width, PILL_HEIGHT);
        ui.block(id("zoom-pill"), pill);
        ui.glass_on_self(pill, PILL_HEIGHT * 0.5, &theme.bar, 1.0);
        let zoom_out_slot = rect_at(pill.x0 + 2.0, pill.y0 + 2.0, PILL_BUTTON, PILL_BUTTON);
        if widgets::icon_button_styled(
            ui,
            id("zoom-out"),
            zoom_out_slot,
            icon::ZOOM_OUT,
            "Zoom out (Ctrl+-)",
            false,
            None,
            PILL_BUTTON * 0.5,
        )
        .clicked
        {
            self.zoom_by(1.0 / ZOOM_STEP, canvas);
        }
        let label = rect_at(zoom_out_slot.x1, zoom_out_slot.y0, LABEL_WIDTH, PILL_BUTTON);
        let response = ui.interact(id("zoom"), label);
        let hover = ui.hover_amount(&response);
        ui.painter.shape(label, PILL_BUTTON * 0.5, theme.fill_hover.alpha(hover), None, None, 1.0);
        ui.painter.text(&format!("{:.0}%", self.zoom_now() * 100.0), label, &theme::CAPTION.center(), theme.text);
        ui.tooltip(&response, "Fit (Ctrl+0) or 100% (Ctrl+1)");
        if response.clicked {
            if self.fit {
                self.fit = false;
                self.zoom = 1.0;
                self.pan = point(0.0, 0.0);
            } else {
                self.fit = true;
            }
        }
        let zoom_in_slot = rect_at(label.x1, zoom_out_slot.y0, PILL_BUTTON, PILL_BUTTON);
        if widgets::icon_button_styled(
            ui,
            id("zoom-in"),
            zoom_in_slot,
            icon::ZOOM_IN,
            "Zoom in (Ctrl+=)",
            false,
            None,
            PILL_BUTTON * 0.5,
        )
        .clicked
        {
            self.zoom_by(ZOOM_STEP, canvas);
        }
    }

    fn zoom_now(&self) -> f32 {
        let size = self.size;
        let canvas = rect(0.0, frame::TITLE_HEIGHT + TOOLBAR_HEIGHT, size.x, size.y);
        let (_, image_scale) = self.view_map(canvas);
        image_scale * self.scale
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Copy,
    Save,
    SaveAs,
    Pin,
    Text,
    External,
    Close,
}
