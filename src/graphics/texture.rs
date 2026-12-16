use windows::core::{Interface, Result};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use super::{DrawConstants, Graphics, QUAD_VERTICES};
use crate::image::BYTES_PER_PIXEL;
use crate::system::BASE_DPI;

const MAX_LEVELS: u32 = 9;

pub struct Texture {
    pub texture: ID3D11Texture2D,
    pub resource_view: ID3D11ShaderResourceView,
    pub width: u32,
    pub height: u32,
    pub levels: u32,
    level_views: Vec<ID3D11ShaderResourceView>,
    level_targets: Vec<ID3D11RenderTargetView>,
}

impl Texture {
    pub fn new(graphics: &Graphics, width: u32, height: u32, pyramid: bool, render_target: bool) -> Result<Texture> {
        let width = width.max(1);
        let height = height.max(1);
        let levels = if pyramid { (u32::BITS - width.max(height).leading_zeros()).min(MAX_LEVELS) } else { 1 };
        let bind = D3D11_BIND_SHADER_RESOURCE.0 | if pyramid || render_target { D3D11_BIND_RENDER_TARGET.0 } else { 0 };
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: levels,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: bind as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        unsafe {
            let mut texture = None;
            graphics.device.CreateTexture2D(&description, None, Some(&mut texture))?;
            let texture: ID3D11Texture2D = texture.unwrap();
            let mut resource_view = None;
            graphics.device.CreateShaderResourceView(&texture, None, Some(&mut resource_view))?;
            let mut level_views = Vec::new();
            let mut level_targets = Vec::new();
            if pyramid || render_target {
                for level in 0..levels {
                    let mut view = None;
                    let resource_view_description = D3D11_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D11_TEX2D_SRV { MostDetailedMip: level, MipLevels: 1 },
                        },
                    };
                    graphics.device.CreateShaderResourceView(
                        &texture,
                        Some(&resource_view_description),
                        Some(&mut view),
                    )?;
                    level_views.push(view.unwrap());
                    let mut target = None;
                    let target_view_description = D3D11_RENDER_TARGET_VIEW_DESC {
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
                        Anonymous: D3D11_RENDER_TARGET_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_RTV { MipSlice: level } },
                    };
                    graphics.device.CreateRenderTargetView(
                        &texture,
                        Some(&target_view_description),
                        Some(&mut target),
                    )?;
                    level_targets.push(target.unwrap());
                }
            }
            Ok(Texture {
                texture,
                resource_view: resource_view.unwrap(),
                width,
                height,
                levels,
                level_views,
                level_targets,
            })
        }
    }

    pub fn from_pixels(
        graphics: &Graphics,
        width: u32,
        height: u32,
        pixels: &[u8],
        stride: u32,
        pyramid: bool,
    ) -> Result<Texture> {
        let texture = Texture::new(graphics, width, height, pyramid, false)?;
        texture.upload(graphics, pixels, stride);
        if pyramid {
            texture.build_pyramid(graphics);
        }
        Ok(texture)
    }

    pub fn upload(&self, graphics: &Graphics, pixels: &[u8], stride: u32) {
        unsafe { graphics.context.UpdateSubresource(&self.texture, 0, None, pixels.as_ptr().cast(), stride, 0) };
    }

    pub fn build_pyramid(&self, graphics: &Graphics) {
        if self.levels < 2 || self.level_targets.is_empty() {
            return;
        }
        unsafe {
            let context = &graphics.context;
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetInputLayout(None);
            context.RSSetState(&graphics.rasterizer);
            context.VSSetShader(&graphics.shaders.vertex, None);
            context.PSSetShader(&graphics.shaders.downsample, None);
            context.VSSetConstantBuffers(0, Some(&[Some(graphics.constants.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(graphics.constants.clone())]));
            context.PSSetSamplers(0, Some(&graphics.samplers()));
            context.OMSetBlendState(&graphics.blend_copy, None, 0xffff_ffff);
            for level in 1..self.levels {
                let (level_width, level_height) = ((self.width >> level).max(1), (self.height >> level).max(1));
                let (source_width, source_height) =
                    ((self.width >> (level - 1)).max(1), (self.height >> (level - 1)).max(1));
                context.PSSetShaderResources(0, Some(&[None]));
                context.OMSetRenderTargets(Some(&[Some(self.level_targets[level as usize].clone())]), None);
                context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                    TopLeftX: 0.0,
                    TopLeftY: 0.0,
                    Width: level_width as f32,
                    Height: level_height as f32,
                    MinDepth: 0.0,
                    MaxDepth: 1.0,
                }]));
                context.RSSetScissorRects(Some(&[windows::Win32::Foundation::RECT {
                    left: 0,
                    top: 0,
                    right: level_width as i32,
                    bottom: level_height as i32,
                }]));
                context.PSSetShaderResources(0, Some(&[Some(self.level_views[level as usize - 1].clone())]));
                graphics.set_constants(&DrawConstants {
                    view: [
                        level_width as f32,
                        level_height as f32,
                        1.0 / level_width as f32,
                        1.0 / level_height as f32,
                    ],
                    rect: [0.0, 0.0, level_width as f32, level_height as f32],
                    extra: [0.0, 0.0, 1.0 / source_width as f32, 1.0 / source_height as f32],
                    ..Default::default()
                });
                context.Draw(QUAD_VERTICES, 0);
            }
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
            context.OMSetBlendState(&graphics.blend_over, None, 0xffff_ffff);
        }
    }

    pub fn target(&self, graphics: &Graphics) -> Result<super::painter::Target> {
        unsafe {
            let target_view = match self.level_targets.first() {
                Some(first) => first.clone(),
                None => {
                    let mut created = None;
                    graphics.device.CreateRenderTargetView(&self.texture, None, Some(&mut created))?;
                    created.unwrap()
                }
            };
            let surface: IDXGISurface = self.texture.cast()?;
            let bitmap = graphics.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&bitmap_properties(true)))?;
            Ok(super::painter::Target { target_view, bitmap, width: self.width, height: self.height })
        }
    }

    pub fn read(&self, graphics: &Graphics) -> Result<Vec<u8>> {
        read_texture(graphics, &self.texture, self.width, self.height)
    }
}

pub fn read_texture(graphics: &Graphics, texture: &ID3D11Texture2D, width: u32, height: u32) -> Result<Vec<u8>> {
    unsafe {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        graphics.device.CreateTexture2D(&description, None, Some(&mut staging))?;
        let staging: ID3D11Texture2D = staging.unwrap();
        graphics.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, None);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        graphics.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let row = width as usize * BYTES_PER_PIXEL;
        let mut out = vec![0u8; row * height as usize];
        for y in 0..height as usize {
            let source = (mapped.pData as *const u8).add(y * mapped.RowPitch as usize);
            std::ptr::copy_nonoverlapping(source, out.as_mut_ptr().add(y * row), row);
        }
        graphics.context.Unmap(&staging, 0);
        Ok(out)
    }
}

pub fn bitmap_properties(target: bool) -> D2D1_BITMAP_PROPERTIES1 {
    D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: BASE_DPI,
        dpiY: BASE_DPI,
        bitmapOptions: if target {
            D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW
        } else {
            D2D1_BITMAP_OPTIONS_NONE
        },
        colorContext: std::mem::ManuallyDrop::new(None),
    }
}
