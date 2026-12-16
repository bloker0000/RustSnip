// switching to our shaders ends the direct2d batch
use windows::core::Interface;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows_numerics::Vector2;

use super::text::{Align, TextStyle, UNLIMITED_LENGTH};
use super::texture::Texture;
use super::{DrawConstants, Graphics, QUAD_VERTICES};
use crate::geometry::*;
use crate::system::BASE_DPI;

#[derive(Clone)]
pub struct Target {
    pub target_view: ID3D11RenderTargetView,
    pub bitmap: ID2D1Bitmap1,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shadow {
    pub opacity: f32,
    pub offset: f32,
    pub softness: f32,
    pub spread: f32,
}

impl Shadow {
    pub const fn new(opacity: f32, offset: f32, softness: f32) -> Shadow {
        Shadow { opacity, offset, softness, spread: 0.0 }
    }
    fn reach(&self) -> f32 {
        self.offset.abs() + self.softness * 2.0 + self.spread.max(0.0) + 2.0
    }
}

/// ported from rustyfiles, lengths in dips
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassStyle {
    /// share of the rim width
    pub depth: f32,
    /// share of the short side
    pub bezel: f32,
    pub max_bezel: f32,
    pub zoom: f32,
    pub dispersion: f32,
    pub blur: f32,
    pub saturate: f32,
    pub luminance: f32,
    pub contrast: f32,
    pub tint: Color,
    pub rim: f32,
    pub rim_width: f32,
    pub shade: f32,
    /// degrees, -135 is top left
    pub light: f32,
    pub rim_frost: f32,
    pub lens: LensLook,
    pub wash: Color,
    pub brightness: f32,
    pub shadow: Option<Shadow>,
    pub solid: Color,
    pub opaque: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LensLook {
    pub frost: f32,
    /// rim = min(rim_max, rim_fraction * short side)
    pub rim_max: f32,
    pub rim_fraction: f32,
    pub depth: f32,
    pub zoom: f32,
    pub brightness: f32,
    pub tint: Color,
    pub highlight: f32,
    pub dark_line: f32,
    pub shadow: f32,
    pub shadow_offset: f32,
    pub shadow_blur: f32,
    pub fill: Color,
    pub border: Color,
}

#[derive(Clone, Copy, Debug)]
pub struct ImageOptions {
    pub opacity: f32,
    pub radius: f32,
    pub tint: Color,
    pub nearest: bool,
    pub opaque: bool,
    pub brightness: f32,
    /// rect, radius, brightness inside
    pub hole: Option<(Rect, f32, f32)>,
    /// cell size in dips, strength, colour
    pub grid: Option<(f32, f32, Color)>,
}

impl Default for ImageOptions {
    fn default() -> ImageOptions {
        ImageOptions {
            opacity: 1.0,
            radius: 0.0,
            tint: Color::WHITE,
            nearest: false,
            opaque: false,
            brightness: 1.0,
            hole: None,
            grid: None,
        }
    }
}

#[derive(PartialEq)]
enum Mode {
    None,
    D3d,
    D2d,
}

pub struct Painter<'a> {
    pub graphics: &'a Graphics,
    target: Target,
    pub scale: f32,
    mode: Mode,
    clips: Vec<Rect>,
    d2d_clip_pushed: bool,
    pub(crate) backdrop: Option<(ID3D11ShaderResourceView, Float4, f32)>,
}

impl<'a> Painter<'a> {
    pub fn new(graphics: &'a Graphics, target: Target, scale: f32) -> Painter<'a> {
        Painter { graphics, target, scale, mode: Mode::None, clips: Vec::new(), d2d_clip_pushed: false, backdrop: None }
    }

    pub fn width(&self) -> f32 {
        self.target.width as f32 / self.scale
    }

    pub fn height(&self) -> f32 {
        self.target.height as f32 / self.scale
    }

    pub fn bounds(&self) -> Rect {
        rect(0.0, 0.0, self.width(), self.height())
    }

    fn to_pixels(&self, area: Rect) -> Float4 {
        [area.x0 * self.scale, area.y0 * self.scale, area.x1 * self.scale, area.y1 * self.scale]
    }

    fn clip_pixels(&self) -> Rect {
        let full = rect(0.0, 0.0, self.target.width as f32, self.target.height as f32);
        match self.clips.last() {
            Some(clip) => clip.scale(self.scale).intersect(&full),
            None => full,
        }
    }

    pub fn clear(&mut self, color: Color) {
        self.d3d();
        unsafe { self.graphics.context.ClearRenderTargetView(&self.target.target_view, &color.premultiplied()) };
    }

    /// target px + offset = backdrop texture px
    pub fn set_backdrop(&mut self, texture: &Texture, offset_pixels: Point) {
        self.backdrop = Some((
            texture.resource_view.clone(),
            [offset_pixels.x, offset_pixels.y, texture.width as f32, texture.height as f32],
            (texture.levels as f32 - 1.0).max(0.0),
        ));
    }

    pub fn target_size(&self) -> (u32, u32) {
        (self.target.width, self.target.height)
    }

    pub fn snapshot(&mut self, texture: &Texture) {
        self.end_d2d();
        self.mode = Mode::None;
        unsafe {
            if let Ok(resource) = self.target.target_view.GetResource() {
                self.graphics.context.CopySubresourceRegion(&texture.texture, 0, 0, 0, 0, &resource, 0, None);
            }
        }
        texture.build_pyramid(self.graphics);
        self.set_backdrop(texture, point(0.0, 0.0));
    }

    pub fn push_clip(&mut self, area: Rect) {
        let clipped = match self.clips.last() {
            Some(last) => area.intersect(last),
            None => area,
        };
        self.clips.push(clipped);
        self.apply_clip();
    }

    pub fn pop_clip(&mut self) {
        self.clips.pop();
        self.apply_clip();
    }

    fn apply_clip(&mut self) {
        match self.mode {
            Mode::D3d => self.scissor(),
            Mode::D2d => {
                self.d2d_pop_clip();
                self.d2d_push_clip();
            }
            Mode::None => {}
        }
    }

    fn scissor(&self) {
        let clip = self.clip_pixels();
        let scissor = RECT {
            left: clip.x0.floor().max(0.0) as i32,
            top: clip.y0.floor().max(0.0) as i32,
            right: clip.x1.ceil().max(0.0) as i32,
            bottom: clip.y1.ceil().max(0.0) as i32,
        };
        unsafe { self.graphics.context.RSSetScissorRects(Some(&[scissor])) };
    }

    fn d2d_push_clip(&mut self) {
        if let Some(clip) = self.clips.last() {
            let clip_rect =
                D2D_RECT_F { left: clip.x0, top: clip.y0, right: clip.x1.max(clip.x0), bottom: clip.y1.max(clip.y0) };
            unsafe { self.graphics.d2d.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_ALIASED) };
            self.d2d_clip_pushed = true;
        }
    }

    fn d2d_pop_clip(&mut self) {
        if self.d2d_clip_pushed {
            unsafe { self.graphics.d2d.PopAxisAlignedClip() };
            self.d2d_clip_pushed = false;
        }
    }

    fn d3d(&mut self) {
        if self.mode == Mode::D3d {
            return;
        }
        // may still be bound from a pyramid build
        unsafe { self.graphics.context.PSSetShaderResources(0, Some(&[None])) };
        self.end_d2d();
        self.graphics.bind_pipeline(&self.target.target_view, self.target.width, self.target.height);
        self.mode = Mode::D3d;
        self.scissor();
    }

    fn d2d(&mut self) -> &ID2D1DeviceContext {
        if self.mode != Mode::D2d {
            unsafe {
                let d2d = &self.graphics.d2d;
                d2d.SetTarget(&self.target.bitmap);
                d2d.SetDpi(BASE_DPI * self.scale, BASE_DPI * self.scale);
                d2d.SetTransform(&windows_numerics::Matrix3x2::identity());
                d2d.BeginDraw();
            }
            self.mode = Mode::D2d;
            self.d2d_push_clip();
        }
        &self.graphics.d2d
    }

    fn end_d2d(&mut self) {
        if self.mode == Mode::D2d {
            self.d2d_pop_clip();
            unsafe {
                if let Err(error) = self.graphics.d2d.EndDraw(None, None) {
                    crate::system::log(&format!("direct2d draw failed: {error}"));
                }
                self.graphics.d2d.SetTarget(None);
            }
            self.mode = Mode::None;
        }
    }

    fn base(&self, quad: Rect) -> DrawConstants {
        let (width, height) = (self.target.width as f32, self.target.height as f32);
        let clip = match self.clips.last() {
            Some(clip) => self.to_pixels(*clip),
            None => [0.0, 0.0, -1.0, -1.0],
        };
        DrawConstants {
            view: [width, height, 1.0 / width, 1.0 / height],
            rect: self.to_pixels(quad),
            clip,
            ..Default::default()
        }
    }

    fn draw(
        &mut self,
        shader: &ID3D11PixelShader,
        constants: &DrawConstants,
        texture: Option<&ID3D11ShaderResourceView>,
    ) {
        self.d3d();
        let graphics = self.graphics;
        graphics.set_constants(constants);
        unsafe {
            graphics.context.PSSetShader(shader, None);
            graphics.context.PSSetShaderResources(0, Some(&[texture.cloned()]));
            graphics.context.Draw(QUAD_VERTICES, 0);
        }
    }

    pub fn shape(
        &mut self,
        area: Rect,
        radius: f32,
        fill: Color,
        border: Option<(f32, Color)>,
        shadow: Option<Shadow>,
        opacity: f32,
    ) {
        if opacity <= 0.0 || area.is_empty() {
            return;
        }
        let reach = shadow.map_or(1.0, |cast| cast.reach());
        let mut constants = self.base(area.grow(reach));
        let scale = self.scale;
        constants.source = self.to_pixels(area);
        constants.color = fill.premultiplied();
        constants.color2 = border.map_or(FLOAT4_ZERO, |stroke| stroke.1.premultiplied());
        constants.shape = [radius * scale, border.map_or(0.0, |stroke| stroke.0 * scale), opacity, 0.0];
        if let Some(shadow) = shadow {
            constants.shadow = [shadow.opacity, shadow.offset * scale, shadow.softness * scale, shadow.spread * scale];
        }
        let shader = self.graphics.shaders.shape.clone();
        self.draw(&shader, &constants, None);
    }

    pub fn fill(&mut self, area: Rect, color: Color) {
        self.shape(area, 0.0, color, None, None, 1.0);
    }

    pub fn image(&mut self, texture: &Texture, destination: Rect, source: Rect, options: &ImageOptions) {
        if options.opacity <= 0.0 || destination.is_empty() {
            return;
        }
        let scale = self.scale;
        let mut constants = self.base(destination);
        constants.source = [
            source.x0 / texture.width as f32,
            source.y0 / texture.height as f32,
            source.x1 / texture.width as f32,
            source.y1 / texture.height as f32,
        ];
        constants.color = [options.tint.r, options.tint.g, options.tint.b, options.opacity];
        let flags = (options.opaque as u32) | ((options.nearest as u32) << 1) | ((options.grid.is_some() as u32) << 2);
        constants.shape = [options.radius * scale, 0.0, 1.0, flags as f32];
        constants.hole2 = [0.0, options.brightness, options.brightness, 0.0];
        if let Some((hole, radius, inside)) = options.hole {
            constants.hole = self.to_pixels(hole);
            constants.hole2 = [radius * scale, options.brightness, inside, 0.0];
        }
        if let Some((cell, strength, color)) = options.grid {
            constants.extra = [cell * scale, strength, 0.0, 0.0];
            constants.color2 = color.premultiplied();
        }
        let shader = self.graphics.shaders.image.clone();
        self.draw(&shader, &constants, Some(&texture.resource_view.clone()));
    }

    pub fn glass(&mut self, area: Rect, radius: f32, style: &GlassStyle, opacity: f32) {
        self.glass_pane(area, radius, style, opacity, true);
    }

    /// square, the system rounds the window
    pub fn window_glass(&mut self, area: Rect, radius: f32, style: &GlassStyle) {
        self.glass_pane(area, radius, style, 1.0, false);
    }

    fn backdrop_for(&self, style: &GlassStyle) -> Option<(ID3D11ShaderResourceView, Float4, f32)> {
        self.backdrop.clone().filter(|_| !style.opaque)
    }

    fn glass_pane(&mut self, area: Rect, radius: f32, style: &GlassStyle, opacity: f32, cut_corners: bool) {
        const SMALL_SIDE: f32 = 160.0;
        const SMALL_BEZEL: f32 = 1.0 / 3.0;
        if opacity <= 0.0 || area.is_empty() {
            return;
        }
        let Some((resource_view, backdrop, max_lod)) = self.backdrop_for(style) else {
            self.shape(area, radius, style.solid, None, style.shadow, opacity);
            return;
        };
        let scale = self.scale;
        let reach = style.shadow.map_or(1.0, |shadow| shadow.offset.abs() + shadow.softness + 2.0);
        let mut constants = self.base(area.grow(reach));
        constants.source = self.to_pixels(area);
        let bezel =
            if area.width().min(area.height()) < SMALL_SIDE { style.bezel.min(SMALL_BEZEL) } else { style.bezel };
        constants.color = [style.wash.r, style.wash.g, style.wash.b, style.wash.a];
        constants.shape = [radius * scale, 0.0, opacity, 0.0];
        constants.shadow =
            style.shadow.map_or(FLOAT4_ZERO, |shadow| [shadow.opacity, shadow.offset, shadow.softness, 0.0]);
        constants.glass_a = [style.depth, bezel, style.max_bezel, style.zoom];
        constants.glass_b = [style.dispersion, style.blur, style.saturate, style.luminance];
        constants.glass_c = [style.contrast, style.rim, style.rim_width, style.shade];
        constants.glass_d = [style.light, style.rim_frost, style.brightness, max_lod];
        constants.tint = [style.tint.r, style.tint.g, style.tint.b, style.tint.a];
        constants.backdrop = backdrop;
        constants.extra = [scale, if cut_corners { 0.0 } else { 1.0 }, 0.0, 0.0];
        let shader = self.graphics.shaders.glass.clone();
        self.draw(&shader, &constants, Some(&resource_view));
    }

    pub fn lens(&mut self, area: Rect, radius: f32, style: &GlassStyle, opacity: f32) {
        if opacity <= 0.0 || area.is_empty() {
            return;
        }
        let lens = &style.lens;
        let Some((resource_view, backdrop, max_lod)) = self.backdrop_for(style) else {
            self.shape(area, radius, lens.fill, Some((1.0, lens.border)), None, opacity);
            return;
        };
        let scale = self.scale;
        let mut constants = self.base(area.grow(lens.shadow_offset + 2.0 * lens.shadow_blur + 2.0));
        constants.source = self.to_pixels(area);
        constants.color = [style.wash.r, style.wash.g, style.wash.b, style.wash.a];
        constants.shape = [radius * scale, 0.0, opacity, 0.0];
        constants.shadow = [lens.shadow, lens.shadow_offset, lens.shadow_blur, 0.0];
        constants.glass_a = [lens.depth, lens.rim_max, lens.rim_fraction, lens.zoom];
        constants.glass_b = [lens.frost, style.saturate, style.luminance, style.contrast];
        constants.glass_c = [lens.brightness, lens.highlight, lens.dark_line, style.light];
        constants.glass_d = [0.0, 0.0, style.brightness, max_lod];
        constants.tint = [lens.tint.r, lens.tint.g, lens.tint.b, lens.tint.a];
        constants.backdrop = backdrop;
        constants.extra = [scale, 0.0, 0.0, 0.0];
        let shader = self.graphics.shaders.lens.clone();
        self.draw(&shader, &constants, Some(&resource_view));
    }

    fn brush(&mut self, color: Color) -> ID2D1SolidColorBrush {
        let brush = self.graphics.brush.clone();
        unsafe { brush.SetColor(&D2D1_COLOR_F { r: color.r, g: color.g, b: color.b, a: color.a }) };
        brush
    }

    pub fn text(&mut self, text: &str, area: Rect, style: &TextStyle, color: Color) {
        if text.is_empty() || color.a <= 0.0 {
            return;
        }
        let Some(layout) = self.graphics.text.layout(text, style, area.width().max(1.0)) else { return };
        let y = area.y0 + (area.height() - layout.height) * 0.5;
        let brush = self.brush(color);
        let d2d = self.d2d().clone();
        unsafe {
            d2d.DrawTextLayout(Vector2 { x: area.x0, y }, &layout.layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }

    pub fn text_at(&mut self, text: &str, at: Point, style: &TextStyle, color: Color) {
        let style = TextStyle { align: Align::Left, ..*style };
        let Some(layout) = self.graphics.text.layout(text, &style, UNLIMITED_LENGTH) else { return };
        let brush = self.brush(color);
        let d2d = self.d2d().clone();
        unsafe {
            d2d.DrawTextLayout(Vector2 { x: at.x, y: at.y }, &layout.layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
    }

    pub fn icon(&mut self, glyph: char, center: Point, size: f32, color: Color) {
        const GLYPH_BOX: f32 = 1000.0;
        if color.a <= 0.0 {
            return;
        }
        let style = TextStyle::new(size).font(super::text::Font::Icons);
        let mut buffer = [0u8; char::MAX_LEN_UTF8];
        let Some(layout) = self.graphics.text.layout(glyph.encode_utf8(&mut buffer), &style, GLYPH_BOX) else { return };
        let brush = self.brush(color);
        let d2d = self.d2d().clone();
        let at = Vector2 { x: center.x - layout.width * 0.5, y: center.y - layout.height * 0.5 };
        unsafe { d2d.DrawTextLayout(at, &layout.layout, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE) };
    }

    pub fn line(&mut self, from: Point, to: Point, width: f32, color: Color) {
        let brush = self.brush(color);
        let stroke = self.graphics.round_stroke.clone();
        let d2d = self.d2d().clone();
        unsafe {
            d2d.DrawLine(Vector2 { x: from.x, y: from.y }, Vector2 { x: to.x, y: to.y }, &brush, width, &stroke);
        }
    }

    pub fn ellipse(
        &mut self,
        center: Point,
        radius_x: f32,
        radius_y: f32,
        fill: Option<Color>,
        stroke: Option<(f32, Color)>,
    ) {
        let ellipse =
            D2D1_ELLIPSE { point: Vector2 { x: center.x, y: center.y }, radiusX: radius_x, radiusY: radius_y };
        if let Some(fill_color) = fill {
            let brush = self.brush(fill_color);
            let d2d = self.d2d().clone();
            unsafe { d2d.FillEllipse(&ellipse, &brush) };
        }
        if let Some((width, color)) = stroke {
            let brush = self.brush(color);
            let d2d = self.d2d().clone();
            unsafe { d2d.DrawEllipse(&ellipse, &brush, width, None) };
        }
    }

    pub fn path(&mut self, points: &[Point], closed: bool) -> Option<ID2D1PathGeometry> {
        if points.len() < 2 {
            return None;
        }
        unsafe {
            let geometry = self.graphics.d2d_factory.CreatePathGeometry().ok()?;
            let sink = geometry.Open().ok()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            sink.BeginFigure(Vector2 { x: points[0].x, y: points[0].y }, D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<Vector2> = points[1..].iter().map(|point| Vector2 { x: point.x, y: point.y }).collect();
            sink.AddLines(&rest);
            sink.EndFigure(if closed { D2D1_FIGURE_END_CLOSED } else { D2D1_FIGURE_END_OPEN });
            sink.Close().ok()?;
            Some(geometry.into())
        }
    }

    pub fn geometry(&mut self, shape: &ID2D1Geometry, fill: Option<Color>, stroke: Option<(f32, Color)>) {
        if let Some(fill_color) = fill {
            let brush = self.brush(fill_color);
            let d2d = self.d2d().clone();
            unsafe {
                d2d.FillGeometry(shape, &brush, None);
            }
        }
        if let Some((width, color)) = stroke {
            let brush = self.brush(color);
            let stroke = self.graphics.round_stroke.clone();
            let d2d = self.d2d().clone();
            unsafe {
                d2d.DrawGeometry(shape, &brush, width, &stroke);
            }
        }
    }

    pub fn polyline(&mut self, points: &[Point], width: f32, color: Color, closed: bool) {
        if let Some(path) = self.path(points, closed) {
            if let Ok(geometry) = path.cast::<ID2D1Geometry>() {
                self.geometry(&geometry, None, Some((width, color)));
            }
        }
    }

    pub fn finish(mut self) {
        self.end_d2d();
        unsafe {
            self.graphics.context.PSSetShaderResources(0, Some(&[None]));
            self.graphics.context.OMSetRenderTargets(None, None);
        }
    }
}
