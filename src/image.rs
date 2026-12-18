// bgra rows, premultiplied
use crate::geometry::*;
use crate::settings::PngLevel;

pub const BYTES_PER_PIXEL: usize = 4;
pub const ALPHA: usize = 3;
pub const RGB_BYTES_PER_PIXEL: usize = 3;
const ROUND_HALF: u32 = 127;

pub mod dib {
    use std::mem::{offset_of, size_of};
    use windows::Win32::Graphics::Gdi::BITMAPINFOHEADER;

    pub const HEADER_SIZE: usize = size_of::<BITMAPINFOHEADER>();
    pub const FIELD_SIZE: usize = size_of::<u32>();
    pub const WIDTH_AT: usize = offset_of!(BITMAPINFOHEADER, biWidth);
    pub const HEIGHT_AT: usize = offset_of!(BITMAPINFOHEADER, biHeight);
    pub const PLANES_AT: usize = offset_of!(BITMAPINFOHEADER, biPlanes);
    pub const BIT_COUNT_AT: usize = offset_of!(BITMAPINFOHEADER, biBitCount);
    pub const COMPRESSION_AT: usize = offset_of!(BITMAPINFOHEADER, biCompression);
    pub const IMAGE_SIZE_AT: usize = offset_of!(BITMAPINFOHEADER, biSizeImage);
    pub const WORD_MASK: usize = 3;
}

#[derive(Clone)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Image {
        Image { width, height, pixels: vec![0; width as usize * height as usize * BYTES_PER_PIXEL] }
    }

    pub fn pixel(&self, x: i32, y: i32) -> [u8; BYTES_PER_PIXEL] {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return [0; BYTES_PER_PIXEL];
        }
        let index = (y as usize * self.width as usize + x as usize) * BYTES_PER_PIXEL;
        [self.pixels[index], self.pixels[index + 1], self.pixels[index + 2], self.pixels[index + ALPHA]]
    }

    pub fn crop(&self, x: i32, y: i32, width: u32, height: u32) -> Image {
        let mut out = Image::new(width.max(1), height.max(1));
        let row = out.width as usize * BYTES_PER_PIXEL;
        for out_y in 0..out.height as i32 {
            let source_y = y + out_y;
            if source_y < 0 || source_y >= self.height as i32 {
                continue;
            }
            let x0 = x.max(0);
            let x1 = (x + out.width as i32).min(self.width as i32);
            if x1 <= x0 {
                continue;
            }
            let source = (source_y as usize * self.width as usize + x0 as usize) * BYTES_PER_PIXEL;
            let destination = out_y as usize * row + (x0 - x) as usize * BYTES_PER_PIXEL;
            let length = (x1 - x0) as usize * BYTES_PER_PIXEL;
            out.pixels[destination..destination + length].copy_from_slice(&self.pixels[source..source + length]);
        }
        out
    }

    pub fn set_opaque(&mut self) {
        for pixel in self.pixels.as_chunks_mut::<BYTES_PER_PIXEL>().0 {
            pixel[3] = 255;
        }
    }

    pub fn is_opaque(&self) -> bool {
        self.pixels.as_chunks::<BYTES_PER_PIXEL>().0.iter().all(|pixel| pixel[3] == 255)
    }

    pub fn to_rgba(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for pixel in self.pixels.as_chunks::<BYTES_PER_PIXEL>().0 {
            let alpha = pixel[3];
            if alpha == 255 || alpha == 0 {
                out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], alpha]);
            } else {
                let straight = |channel: u8| ((channel as u32 * 255 + alpha as u32 / 2) / alpha as u32).min(255) as u8;
                out.extend_from_slice(&[straight(pixel[2]), straight(pixel[1]), straight(pixel[0]), alpha]);
            }
        }
        out
    }

    pub fn to_rgb(&self) -> Vec<u8> {
        // transparent parts land on white
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * RGB_BYTES_PER_PIXEL);
        for pixel in self.pixels.as_chunks::<BYTES_PER_PIXEL>().0 {
            let alpha = pixel[3] as u32;
            let on_white = |channel: u8| (channel as u32 + (255 - alpha)).min(255) as u8;
            out.extend_from_slice(&[on_white(pixel[2]), on_white(pixel[1]), on_white(pixel[0])]);
        }
        out
    }

    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Image {
        let mut pixels = Vec::with_capacity(rgba.len());
        for pixel in rgba.as_chunks::<BYTES_PER_PIXEL>().0 {
            let alpha = pixel[3] as u32;
            let premultiply = |channel: u8| ((channel as u32 * alpha + ROUND_HALF) / 255) as u8;
            pixels.extend_from_slice(&[premultiply(pixel[2]), premultiply(pixel[1]), premultiply(pixel[0]), pixel[3]]);
        }
        Image { width, height, pixels }
    }

    pub fn fit(&self, max_width: u32, max_height: u32) -> Image {
        let scale = (max_width as f32 / self.width as f32).min(max_height as f32 / self.height as f32).min(1.0);
        let (width, height) =
            (((self.width as f32 * scale).round() as u32).max(1), ((self.height as f32 * scale).round() as u32).max(1));
        self.resize(width, height)
    }

    pub fn resize(&self, width: u32, height: u32) -> Image {
        if width == self.width && height == self.height {
            return self.clone();
        }
        let mut out = Image::new(width, height);
        let step_x = self.width as f32 / width as f32;
        let step_y = self.height as f32 / height as f32;
        for y in 0..height {
            let y0 = (y as f32 * step_y) as u32;
            let y1 = (((y + 1) as f32 * step_y).ceil() as u32).clamp(y0 + 1, self.height);
            for x in 0..width {
                let x0 = (x as f32 * step_x) as u32;
                let x1 = (((x + 1) as f32 * step_x).ceil() as u32).clamp(x0 + 1, self.width);
                let mut sums = [0u32; BYTES_PER_PIXEL];
                for source_y in y0..y1 {
                    let row = (source_y * self.width) as usize * BYTES_PER_PIXEL;
                    for source_x in x0..x1 {
                        let index = row + source_x as usize * BYTES_PER_PIXEL;
                        for channel in 0..4 {
                            sums[channel] += self.pixels[index + channel] as u32;
                        }
                    }
                }
                let count = (y1 - y0) * (x1 - x0);
                let target_index = (y * width + x) as usize * BYTES_PER_PIXEL;
                for channel in 0..4 {
                    out.pixels[target_index + channel] = ((sums[channel] + count / 2) / count) as u8;
                }
            }
        }
        out
    }

    /// bilinear, 0 to 255, transparent outside
    pub fn sample(&self, x: f32, y: f32) -> [f32; BYTES_PER_PIXEL] {
        let (left, top) = (x.floor(), y.floor());
        let (right_weight, bottom_weight) = (x - left, y - top);
        let (left, top) = (left as i32, top as i32);
        let corners = [
            (0, 0, (1.0 - right_weight) * (1.0 - bottom_weight)),
            (1, 0, right_weight * (1.0 - bottom_weight)),
            (0, 1, (1.0 - right_weight) * bottom_weight),
            (1, 1, right_weight * bottom_weight),
        ];
        let mut out = [0.0; BYTES_PER_PIXEL];
        for (step_x, step_y, weight) in corners {
            if weight <= 0.0 {
                continue;
            }
            let pixel = self.pixel(left + step_x, top + step_y);
            for (channel, value) in out.iter_mut().zip(pixel) {
                *channel += value as f32 * weight;
            }
        }
        out
    }

    pub fn mask_polygon(&mut self, points: &[Point]) {
        const MIN_POINTS: usize = 3;
        if points.len() < MIN_POINTS {
            return;
        }
        let width = self.width as usize;
        const SUBSAMPLES: usize = 4;
        let mut coverage = vec![0u8; width];
        for y in 0..self.height as usize {
            coverage.iter_mut().for_each(|cell| *cell = 0);
            for sample in 0..SUBSAMPLES {
                let sample_y = y as f32 + (sample as f32 + 0.5) / SUBSAMPLES as f32;
                let mut crossings: Vec<f32> = Vec::new();
                for i in 0..points.len() {
                    let start = points[i];
                    let end = points[(i + 1) % points.len()];
                    if (start.y <= sample_y && end.y > sample_y) || (end.y <= sample_y && start.y > sample_y) {
                        crossings.push(start.x + (sample_y - start.y) / (end.y - start.y) * (end.x - start.x));
                    }
                }
                crossings.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
                for pair in crossings.as_chunks::<2>().0 {
                    let x0 = pair[0].max(0.0);
                    let x1 = pair[1].min(width as f32);
                    let mut x = x0.floor() as usize;
                    while (x as f32) < x1 && x < width {
                        let left = (x as f32).max(x0);
                        let right = ((x + 1) as f32).min(x1);
                        let part = ((right - left).max(0.0) * 255.0 / SUBSAMPLES as f32) as u32;
                        coverage[x] = (coverage[x] as u32 + part).min(255) as u8;
                        x += 1;
                    }
                }
            }
            let row = &mut self.pixels[y * width * BYTES_PER_PIXEL..][..width * BYTES_PER_PIXEL];
            for (pixel, &cell) in row.as_chunks_mut::<BYTES_PER_PIXEL>().0.iter_mut().zip(&coverage) {
                for channel in pixel {
                    *channel = ((*channel as u32 * cell as u32 + ROUND_HALF) / 255) as u8;
                }
            }
        }
    }

    pub fn pixelate_region(&mut self, area: Rect, block: u32) {
        let block = block.max(2) as i32;
        let x0 = area.x0.max(0.0) as i32;
        let y0 = area.y0.max(0.0) as i32;
        let x1 = (area.x1.min(self.width as f32)) as i32;
        let y1 = (area.y1.min(self.height as f32)) as i32;
        let mut block_y = y0;
        while block_y < y1 {
            let mut block_x = x0;
            while block_x < x1 {
                let (block_end_x, block_end_y) = ((block_x + block).min(x1), (block_y + block).min(y1));
                let mut sums = [0u32; BYTES_PER_PIXEL];
                let mut count = 0u32;
                for y in block_y..block_end_y {
                    for x in block_x..block_end_x {
                        let index = (y as usize * self.width as usize + x as usize) * BYTES_PER_PIXEL;
                        for channel in 0..4 {
                            sums[channel] += self.pixels[index + channel] as u32;
                        }
                        count += 1;
                    }
                }
                if count > 0 {
                    let average: Vec<u8> = sums.iter().map(|sum| (sum / count) as u8).collect();
                    for y in block_y..block_end_y {
                        for x in block_x..block_end_x {
                            let index = (y as usize * self.width as usize + x as usize) * BYTES_PER_PIXEL;
                            self.pixels[index..index + BYTES_PER_PIXEL].copy_from_slice(&average);
                        }
                    }
                }
                block_x += block;
            }
            block_y += block;
        }
    }
}

pub fn encode_png(image: &Image, level: PngLevel) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, image.width, image.height);
        let opaque = image.is_opaque();
        let data = if opaque {
            encoder.set_color(png::ColorType::Rgb);
            image.to_rgb()
        } else {
            encoder.set_color(png::ColorType::Rgba);
            image.to_rgba()
        };
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(match level {
            PngLevel::Fast => png::Compression::Fast,
            PngLevel::Balanced => png::Compression::Balanced,
            PngLevel::Small => png::Compression::High,
        });
        let mut writer = encoder.write_header().map_err(|error| error.to_string())?;
        writer.write_image_data(&data).map_err(|error| error.to_string())?;
        writer.finish().map_err(|error| error.to_string())?;
    }
    Ok(out)
}

pub fn decode_png(bytes: &[u8]) -> Result<Image, String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
    let mut buffer = vec![0; reader.output_buffer_size().ok_or("image too large")?];
    let info = reader.next_frame(&mut buffer).map_err(|error| error.to_string())?;
    let (width, height) = (info.width, info.height);
    let data = &buffer[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => data
            .as_chunks::<RGB_BYTES_PER_PIXEL>()
            .0
            .iter()
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => {
            data.as_chunks::<2>().0.iter().flat_map(|pixel| [pixel[0], pixel[0], pixel[0], pixel[1]]).collect()
        }
        png::ColorType::Grayscale => data.iter().flat_map(|&gray| [gray, gray, gray, 255]).collect(),
        png::ColorType::Indexed => return Err("palette png not expanded".into()),
    };
    Ok(Image::from_rgba(width, height, &rgba))
}

pub fn load_png(path: &std::path::Path) -> Result<Image, String> {
    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
    decode_png(&bytes)
}

/// 24 bit bottom up
pub fn encode_dib(image: &Image) -> Vec<u8> {
    const BITS_PER_PIXEL: u8 = 24;
    let (width, height) = (image.width as usize, image.height as usize);
    let stride = (width * RGB_BYTES_PER_PIXEL + dib::WORD_MASK) & !dib::WORD_MASK;
    let mut dib = vec![0u8; dib::HEADER_SIZE + stride * height];
    let put =
        |bytes: &mut [u8], at: usize, value: u32| bytes[at..at + dib::FIELD_SIZE].copy_from_slice(&value.to_le_bytes());
    put(&mut dib, 0, dib::HEADER_SIZE as u32);
    put(&mut dib, dib::WIDTH_AT, image.width);
    put(&mut dib, dib::HEIGHT_AT, image.height);
    dib[dib::PLANES_AT] = 1;
    dib[dib::BIT_COUNT_AT] = BITS_PER_PIXEL;
    put(&mut dib, dib::IMAGE_SIZE_AT, (stride * height) as u32);
    let rgb = image.to_rgb();
    for (row, target) in dib[dib::HEADER_SIZE..].chunks_exact_mut(stride).enumerate() {
        let source = &rgb[(height - 1 - row) * width * RGB_BYTES_PER_PIXEL..][..width * RGB_BYTES_PER_PIXEL];
        for (pixel, out) in
            source.as_chunks::<RGB_BYTES_PER_PIXEL>().0.iter().zip(target.as_chunks_mut::<RGB_BYTES_PER_PIXEL>().0)
        {
            *out = [pixel[2], pixel[1], pixel[0]];
        }
    }
    dib
}
