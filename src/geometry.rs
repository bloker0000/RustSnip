// ui code works in dips

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

impl Point {
    pub fn length(self) -> f32 {
        (self.x * self.x + self.y * self.y).sqrt()
    }
    pub fn distance(self, other: Point) -> f32 {
        (self - other).length()
    }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, other: Point) -> Point {
        point(self.x + other.x, self.y + other.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, other: Point) -> Point {
        point(self.x - other.x, self.y - other.y)
    }
}

impl std::ops::Mul<f32> for Point {
    type Output = Point;
    fn mul(self, factor: f32) -> Point {
        point(self.x * factor, self.y * factor)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

pub const fn rect(x0: f32, y0: f32, x1: f32, y1: f32) -> Rect {
    Rect { x0, y0, x1, y1 }
}

pub fn rect_at(x: f32, y: f32, width: f32, height: f32) -> Rect {
    rect(x, y, x + width, y + height)
}

pub fn rect_between(from: Point, to: Point) -> Rect {
    rect(from.x.min(to.x), from.y.min(to.y), from.x.max(to.x), from.y.max(to.y))
}

impl Rect {
    pub fn width(&self) -> f32 {
        self.x1 - self.x0
    }
    pub fn height(&self) -> f32 {
        self.y1 - self.y0
    }
    pub fn min(&self) -> Point {
        point(self.x0, self.y0)
    }
    pub fn max(&self) -> Point {
        point(self.x1, self.y1)
    }
    pub fn center(&self) -> Point {
        point((self.x0 + self.x1) * 0.5, (self.y0 + self.y1) * 0.5)
    }
    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.x0 && point.x < self.x1 && point.y >= self.y0 && point.y < self.y1
    }
    pub fn inflate(&self, horizontal: f32, vertical: f32) -> Rect {
        rect(self.x0 - horizontal, self.y0 - vertical, self.x1 + horizontal, self.y1 + vertical)
    }
    pub fn grow(&self, amount: f32) -> Rect {
        self.inflate(amount, amount)
    }
    pub fn shrink(&self, amount: f32) -> Rect {
        self.inflate(-amount, -amount)
    }
    pub fn offset(&self, by: Point) -> Rect {
        rect(self.x0 + by.x, self.y0 + by.y, self.x1 + by.x, self.y1 + by.y)
    }
    pub fn scale(&self, factor: f32) -> Rect {
        rect(self.x0 * factor, self.y0 * factor, self.x1 * factor, self.y1 * factor)
    }
    pub fn intersect(&self, other: &Rect) -> Rect {
        rect(self.x0.max(other.x0), self.y0.max(other.y0), self.x1.min(other.x1), self.y1.min(other.y1))
    }
    pub fn lerp(&self, other: &Rect, amount: f32) -> Rect {
        rect(
            self.x0 + (other.x0 - self.x0) * amount,
            self.y0 + (other.y0 - self.y0) * amount,
            self.x1 + (other.x1 - self.x1) * amount,
            self.y1 + (other.y1 - self.y1) * amount,
        )
    }
    pub fn round(&self) -> Rect {
        rect(self.x0.round(), self.y0.round(), self.x1.round(), self.y1.round())
    }
    pub fn normalized(&self) -> Rect {
        rect_between(point(self.x0, self.y0), point(self.x1, self.y1))
    }
    pub fn centered(center: Point, width: f32, height: f32) -> Rect {
        rect(center.x - width * 0.5, center.y - height * 0.5, center.x + width * 0.5, center.y + height * 0.5)
    }
    pub fn take_left(&self, width: f32) -> (Rect, Rect) {
        (rect(self.x0, self.y0, self.x0 + width, self.y1), rect(self.x0 + width, self.y0, self.x1, self.y1))
    }
    pub fn take_right(&self, width: f32) -> (Rect, Rect) {
        (rect(self.x1 - width, self.y0, self.x1, self.y1), rect(self.x0, self.y0, self.x1 - width, self.y1))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Color {
    Color { r, g, b, a }
}

pub fn hex(value: u32) -> Color {
    const RED_SHIFT: u32 = 16;
    const GREEN_SHIFT: u32 = 8;
    rgb8((value >> RED_SHIFT) as u8, (value >> GREEN_SHIFT) as u8, value as u8)
}

pub fn rgb8(r: u8, g: u8, b: u8) -> Color {
    rgba(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0)
}

pub type Float4 = [f32; 4];
pub const FLOAT4_ZERO: Float4 = [0.0; 4];

impl Color {
    pub const TRANSPARENT: Color = rgba(0.0, 0.0, 0.0, 0.0);
    pub const WHITE: Color = rgba(1.0, 1.0, 1.0, 1.0);
    pub const BLACK: Color = rgba(0.0, 0.0, 0.0, 1.0);

    pub fn alpha(self, factor: f32) -> Color {
        rgba(self.r, self.g, self.b, self.a * factor)
    }
    pub fn with_alpha(self, alpha: f32) -> Color {
        rgba(self.r, self.g, self.b, alpha)
    }
    pub fn lerp(self, other: Color, amount: f32) -> Color {
        rgba(
            self.r + (other.r - self.r) * amount,
            self.g + (other.g - self.g) * amount,
            self.b + (other.b - self.b) * amount,
            self.a + (other.a - self.a) * amount,
        )
    }
    pub fn premultiplied(self) -> Float4 {
        [self.r * self.a, self.g * self.a, self.b * self.a, self.a]
    }
    pub fn luma(self) -> f32 {
        // rec. 709
        const RED_WEIGHT: f32 = 0.2126;
        const GREEN_WEIGHT: f32 = 0.7152;
        const BLUE_WEIGHT: f32 = 0.0722;
        RED_WEIGHT * self.r + GREEN_WEIGHT * self.g + BLUE_WEIGHT * self.b
    }
    pub fn to_hex(self) -> String {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02X}{:02X}{:02X}", channel(self.r), channel(self.g), channel(self.b))
    }
    pub fn from_hex(text: &str) -> Option<Color> {
        const DIGITS: usize = 6;
        const RADIX: u32 = 16;
        let digits = text.trim().trim_start_matches('#');
        (digits.len() == DIGITS).then(|| u32::from_str_radix(digits, RADIX).ok().map(hex)).flatten()
    }
}

pub fn clamp01(value: f32) -> f32 {
    value.clamp(0.0, 1.0)
}

pub fn lerp(from: f32, to: f32, amount: f32) -> f32 {
    from + (to - from) * amount
}

pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let ratio = clamp01((x - edge0) / (edge1 - edge0));
    ratio * ratio * (3.0 - 2.0 * ratio)
}
