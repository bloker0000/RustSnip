// the frame around every snip: a color, a gradient, a picture or a pattern
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use crate::geometry::*;
use crate::image::{Image, ALPHA, BYTES_PER_PIXEL};
use crate::settings::{BorderStyle, PatternShape, Settings};
use crate::system::log;

/// premultiplied bgra, 0 to 1
type Paint = [f32; BYTES_PER_PIXEL];

const CLEAR: Paint = [0.0; BYTES_PER_PIXEL];
const FALLBACK_COLOR: u32 = 0x7F7F7F;

/// ordered dither, against banding in gradients and shadows
const BAYER: [[f32; BAYER_SIDE]; BAYER_SIDE] =
    [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];
const BAYER_SIDE: usize = 4;
const BAYER_LEVELS: f32 = 16.0;

pub fn apply(image: &Image, settings: &Settings) -> Image {
    // below this a thread costs more than it saves
    const MIN_BAND_ROWS: u32 = 64;
    let border = settings.border_width;
    let (width, height) = (image.width + 2 * border, image.height + 2 * border);
    let snip = rect_at(border as f32, border as f32, image.width as f32, image.height as f32);
    let radius = settings.border_radius as f32;
    let fill = Fill::new(settings, width, height);
    let shadow = Shadow::new(settings, snip, radius, image);
    let background = |x: u32, y: u32| {
        let (center_x, center_y) = (x as f32 + 0.5, y as f32 + 0.5);
        let paint = fill.at(center_x, center_y);
        shadow.as_ref().map_or(paint, |shadow| shadow.under(paint, center_x, center_y))
    };
    let mut out = Image::new(width, height);
    let row_bytes = width as usize * BYTES_PER_PIXEL;
    let snip_row_bytes = image.width as usize * BYTES_PER_PIXEL;
    let snip_start = border as usize * BYTES_PER_PIXEL;
    let threads = std::thread::available_parallelism().map_or(1, |count| count.get()) as u32;
    let band_rows = height.div_ceil(threads).max(MIN_BAND_ROWS);
    std::thread::scope(|scope| {
        for (band, pixels) in out.pixels.chunks_mut(band_rows as usize * row_bytes).enumerate() {
            let background = &background;
            scope.spawn(move || {
                for (offset, row) in pixels.chunks_mut(row_bytes).enumerate() {
                    let y = band as u32 * band_rows + offset as u32;
                    let snip_row = y.checked_sub(border).filter(|row| *row < image.height);
                    let (left_end, right_start) =
                        if snip_row.is_some() { (border, border + image.width) } else { (width, width) };
                    for x in (0..left_end).chain(right_start..width) {
                        store(row, x, y, background(x, y));
                    }
                    if let Some(snip_row) = snip_row {
                        let source = &image.pixels[snip_row as usize * snip_row_bytes..][..snip_row_bytes];
                        row[snip_start..snip_start + snip_row_bytes].copy_from_slice(source);
                    }
                }
            });
        }
    });
    if radius > 0.0 {
        if border > 0 {
            each_corner_pixel(snip, radius, |x, y, coverage| {
                let pixel = image.pixel((x - border) as i32, (y - border) as i32).map(|channel| channel as f32 / 255.0);
                let row = &mut out.pixels[y as usize * row_bytes..][..row_bytes];
                store(row, x, y, mix(background(x, y), pixel, coverage));
            });
        }
        // concentric while the border is thin, so it stays even around the bend
        let outer_radius = radius + (border as f32).min(radius);
        each_corner_pixel(rect(0.0, 0.0, width as f32, height as f32), outer_radius, |x, y, coverage| {
            let index = y as usize * row_bytes + x as usize * BYTES_PER_PIXEL;
            for channel in &mut out.pixels[index..index + BYTES_PER_PIXEL] {
                *channel = (*channel as f32 * coverage).round() as u8;
            }
        });
    }
    out
}

enum Fill {
    Solid(Paint),
    Gradient { from: Paint, to: Paint, direction: Point, center: Point, reach: f32 },
    Picture(Cover),
    Pattern(Pattern),
}

impl Fill {
    fn new(settings: &Settings, width: u32, height: u32) -> Fill {
        let base = paint(color(&settings.border_color));
        let center = point(width as f32 * 0.5, height as f32 * 0.5);
        match settings.border_style {
            BorderStyle::Solid => Fill::Solid(base),
            BorderStyle::Gradient => {
                let angle = settings.border_gradient_angle.to_radians();
                let direction = point(angle.cos(), angle.sin());
                let reach = (width as f32 * direction.x.abs() + height as f32 * direction.y.abs()) * 0.5;
                let to = paint(color(&settings.border_second_color));
                Fill::Gradient { from: base, to, direction, center, reach: reach.max(1.0) }
            }
            BorderStyle::Picture => match picture(&settings.border_image) {
                Some(picture) => Fill::Picture(Cover::new(picture, width, height, base)),
                None => Fill::Solid(base),
            },
            BorderStyle::Pattern => Fill::Pattern(Pattern::new(settings, center, base)),
        }
    }

    fn at(&self, x: f32, y: f32) -> Paint {
        match self {
            Fill::Solid(paint) => *paint,
            Fill::Gradient { from, to, direction, center, reach } => {
                let along = (x - center.x) * direction.x + (y - center.y) * direction.y;
                mix(*from, *to, clamp01((along / reach + 1.0) * 0.5))
            }
            Fill::Picture(cover) => cover.at(x, y),
            Fill::Pattern(pattern) => pattern.at(x, y),
        }
    }
}

/// a picture scaled to cover the whole canvas, centred
struct Cover {
    picture: Arc<Picture>,
    level: usize,
    scale: f32,
    center: Point,
    behind: Paint,
}

impl Cover {
    fn new(picture: Arc<Picture>, width: u32, height: u32, behind: Paint) -> Cover {
        let full = &picture.levels[0];
        let scale = (width as f32 / full.width as f32).max(height as f32 / full.height as f32);
        let level = picture.level_for(full.width as f32 * scale, full.height as f32 * scale);
        let scale = scale * full.width as f32 / picture.levels[level].width as f32;
        Cover { picture, level, scale, center: point(width as f32 * 0.5, height as f32 * 0.5), behind }
    }

    fn at(&self, x: f32, y: f32) -> Paint {
        let level = &self.picture.levels[self.level];
        let (width, height) = (level.width as f32, level.height as f32);
        let source_x = ((x - self.center.x) / self.scale + width * 0.5 - 0.5).clamp(0.0, width - 1.0);
        let source_y = ((y - self.center.y) / self.scale + height * 0.5 - 0.5).clamp(0.0, height - 1.0);
        over(unit(level.sample(source_x, source_y)), self.behind)
    }
}

/// shapes or an image in a grid, centred on the canvas
struct Pattern {
    shape: PatternShape,
    ink: Paint,
    behind: Paint,
    /// the image, its level, and tile pixels per level pixel
    logo: Option<(Arc<Picture>, usize, f32)>,
    tile: Point,
    cell: Point,
    stagger: bool,
    cos: f32,
    sin: f32,
    center: Point,
    opacity: f32,
}

impl Pattern {
    fn new(settings: &Settings, center: Point, behind: Paint) -> Pattern {
        let size = settings.border_pattern_size.max(1) as f32;
        let gap = settings.border_pattern_gap as f32;
        let logo = (settings.border_pattern == PatternShape::Image).then(|| picture(&settings.border_image)).flatten();
        let tile = logo.as_ref().map_or(point(size, size), |picture| {
            let full = &picture.levels[0];
            let longest = full.width.max(full.height) as f32;
            point(size * full.width as f32 / longest, size * full.height as f32 / longest)
        });
        let logo = logo.map(|picture| {
            let level = picture.level_for(tile.x, tile.y);
            let scale = tile.x / picture.levels[level].width as f32;
            (picture, level, scale)
        });
        let tilt = settings.border_pattern_tilt.to_radians();
        Pattern {
            shape: settings.border_pattern,
            ink: scale(paint(color(&settings.border_second_color)), settings.border_pattern_opacity),
            behind,
            logo,
            tile,
            cell: point(tile.x + gap, tile.y + gap),
            stagger: settings.border_pattern_stagger,
            cos: tilt.cos(),
            sin: tilt.sin(),
            center,
            opacity: settings.border_pattern_opacity,
        }
    }

    fn at(&self, x: f32, y: f32) -> Paint {
        let (offset_x, offset_y) = (x - self.center.x, y - self.center.y);
        let along = offset_x * self.cos + offset_y * self.sin;
        let across = offset_y * self.cos - offset_x * self.sin;
        let row = (across / self.cell.y).round();
        let shift = if self.stagger && row.rem_euclid(2.0) == 1.0 { self.cell.x * 0.5 } else { 0.0 };
        // from the centre of the nearest cell
        let local_x = along + shift - ((along + shift) / self.cell.x).round() * self.cell.x;
        let local_y = across - row * self.cell.y;
        let (half_width, half_height) = (self.tile.x * 0.5, self.tile.y * 0.5);
        let inside = |half: f32, offset: f32| clamp01(half - offset.abs() + 0.5);
        let ink = match self.shape {
            PatternShape::Dots => scale(self.ink, clamp01(half_width - local_x.hypot(local_y) + 0.5)),
            PatternShape::Squares => scale(self.ink, inside(half_width, local_x) * inside(half_height, local_y)),
            PatternShape::Stripes => scale(self.ink, inside(half_height, local_y)),
            PatternShape::Image => match &self.logo {
                Some((picture, level, tile_per_level)) => {
                    let source = picture.levels[*level].sample(
                        (local_x + half_width) / tile_per_level - 0.5,
                        (local_y + half_height) / tile_per_level - 0.5,
                    );
                    scale(unit(source), self.opacity)
                }
                None => CLEAR,
            },
        };
        over(ink, self.behind)
    }
}

struct Shadow {
    area: Rect,
    radius: f32,
    softness: f32,
    opacity: f32,
}

impl Shadow {
    fn new(settings: &Settings, snip: Rect, radius: f32, image: &Image) -> Option<Shadow> {
        // fades out before the outer edge
        const SOFTNESS_PER_BORDER: f32 = 0.3;
        const DROP_PER_SOFTNESS: f32 = 0.5;
        const DARKEST: f32 = 0.8;
        let border = settings.border_width as f32;
        // a freeform snip isn't the rectangle this shadow is shaped like
        if settings.border_shadow <= 0.0 || border <= 0.0 || !image.is_opaque() {
            return None;
        }
        let softness = (border * SOFTNESS_PER_BORDER).max(1.0);
        Some(Shadow {
            area: snip.offset(point(0.0, softness * DROP_PER_SOFTNESS)),
            radius,
            softness,
            opacity: settings.border_shadow * DARKEST,
        })
    }

    fn under(&self, paint: Paint, x: f32, y: f32) -> Paint {
        // logistic curve, close to a blurred edge
        const GAUSSIAN_SLOPE: f32 = 1.702;
        const REACH_IN_SOFTNESS: f32 = 5.0;
        let distance = rounded_distance(self.area, self.radius, x, y);
        if distance > self.softness * REACH_IN_SOFTNESS {
            return paint;
        }
        let shade = self.opacity / (1.0 + (GAUSSIAN_SLOPE * distance / self.softness).exp());
        over([0.0, 0.0, 0.0, shade], paint)
    }
}

/// a decoded image with its halvings, largest first
struct Picture {
    path: PathBuf,
    modified: SystemTime,
    levels: Vec<Image>,
}

impl Picture {
    /// the smallest level at least this big
    fn level_for(&self, width: f32, height: f32) -> usize {
        self.levels.iter().rposition(|level| level.width as f32 >= width && level.height as f32 >= height).unwrap_or(0)
    }
}

thread_local! {
    static PICTURE: RefCell<Option<Arc<Picture>>> = const { RefCell::new(None) };
}

/// decoded once per file and change
fn picture(path: &str) -> Option<Arc<Picture>> {
    let path = PathBuf::from(path.trim());
    let modified = std::fs::metadata(&path).and_then(|metadata| metadata.modified()).ok()?;
    let picture = PICTURE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let fresh = cache.as_ref().is_some_and(|picture| picture.path == path && picture.modified == modified);
        if !fresh {
            let levels = match crate::export::load_image(&path) {
                Ok(image) => halvings(image),
                Err(error) => {
                    log(&format!("border image {} unreadable: {error}", path.display()));
                    Vec::new()
                }
            };
            *cache = Some(Arc::new(Picture { path, modified, levels }));
        }
        cache.as_ref().cloned()
    });
    picture.filter(|picture| !picture.levels.is_empty())
}

fn halvings(image: Image) -> Vec<Image> {
    const SMALLEST_SIDE: u32 = 8;
    let mut levels = vec![image];
    while let Some(half) = levels
        .last()
        .filter(|last| last.width.min(last.height) >= 2 * SMALLEST_SIDE)
        .map(|last| last.resize(last.width / 2, last.height / 2))
    {
        levels.push(half);
    }
    levels
}

/// pixels a rounded corner of `area` cuts into, with how much of each stays
fn each_corner_pixel(area: Rect, radius: f32, mut visit: impl FnMut(u32, u32, f32)) {
    let radius = fitted_radius(area, radius);
    // the soft edge spills a pixel past the curve
    let reach = radius.ceil() as u32 + 1;
    let (x0, y0, x1, y1) = (area.x0 as u32, area.y0 as u32, area.x1 as u32, area.y1 as u32);
    for y in ends(y0, y1, reach) {
        for x in ends(x0, x1, reach) {
            let coverage = clamp01(0.5 - rounded_distance(area, radius, x as f32 + 0.5, y as f32 + 0.5));
            if coverage < 1.0 {
                visit(x, y, coverage);
            }
        }
    }
}

/// the first and last `reach` of start..end, each once
fn ends(start: u32, end: u32, reach: u32) -> impl Iterator<Item = u32> {
    let first_end = (start + reach).min(end);
    (start..first_end).chain(end.saturating_sub(reach).max(first_end)..end)
}

fn fitted_radius(area: Rect, radius: f32) -> f32 {
    radius.min(area.width() * 0.5).min(area.height() * 0.5)
}

/// negative inside
fn rounded_distance(area: Rect, radius: f32, x: f32, y: f32) -> f32 {
    let radius = fitted_radius(area, radius);
    let center = area.center();
    let corner_x = (x - center.x).abs() - (area.width() * 0.5 - radius);
    let corner_y = (y - center.y).abs() - (area.height() * 0.5 - radius);
    corner_x.max(0.0).hypot(corner_y.max(0.0)) + corner_x.max(corner_y).min(0.0) - radius
}

fn store(row: &mut [u8], x: u32, y: u32, paint: Paint) {
    let dither = (BAYER[y as usize % BAYER_SIDE][x as usize % BAYER_SIDE] + 0.5) / BAYER_LEVELS - 0.5;
    let index = x as usize * BYTES_PER_PIXEL;
    for (target, value) in row[index..index + BYTES_PER_PIXEL].iter_mut().zip(paint) {
        // the cast saturates, the half rounds
        *target = (value * 255.0 + dither + 0.5) as u8;
    }
}

fn color(text: &str) -> Color {
    Color::from_hex(text).unwrap_or(hex(FALLBACK_COLOR))
}

fn paint(color: Color) -> Paint {
    [color.b * color.a, color.g * color.a, color.r * color.a, color.a]
}

/// from 0 to 255
fn unit(sample: [f32; BYTES_PER_PIXEL]) -> Paint {
    sample.map(|channel| channel / 255.0)
}

fn scale(paint: Paint, factor: f32) -> Paint {
    paint.map(|channel| channel * factor)
}

fn over(top: Paint, bottom: Paint) -> Paint {
    let rest = 1.0 - top[ALPHA];
    std::array::from_fn(|channel| top[channel] + bottom[channel] * rest)
}

fn mix(from: Paint, to: Paint, amount: f32) -> Paint {
    std::array::from_fn(|channel| lerp(from[channel], to[channel], amount))
}
