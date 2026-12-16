use windows::core::{Interface, Result};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

use super::painter::Target;
use super::texture::bitmap_properties;
use super::Graphics;

pub struct Surface {
    swapchain: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    views: Option<Target>,
    pub width: u32,
    pub height: u32,
}

impl Surface {
    pub fn new(graphics: &Graphics, hwnd: HWND, width: u32, height: u32) -> Result<Surface> {
        let (width, height) = (width.max(1), height.max(1));
        unsafe {
            let description = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                Stereo: false.into(),
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                Flags: 0,
            };
            let swapchain =
                graphics.dxgi_factory.CreateSwapChainForComposition(&graphics.device, &description, None)?;
            let target = graphics.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = graphics.dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            graphics.dcomp.Commit()?;
            Ok(Surface { swapchain, _target: target, _visual: visual, views: None, width, height })
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return Ok(());
        }
        self.views = None;
        unsafe { self.swapchain.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))? };
        self.width = width;
        self.height = height;
        Ok(())
    }

    /// flip model: buffer 0 is always the back buffer
    pub fn target(&mut self, graphics: &Graphics) -> Result<Target> {
        if self.views.is_none() {
            unsafe {
                let buffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
                let mut target_view = None;
                graphics.device.CreateRenderTargetView(&buffer, None, Some(&mut target_view))?;
                let surface: IDXGISurface = buffer.cast()?;
                let bitmap = graphics.d2d.CreateBitmapFromDxgiSurface(&surface, Some(&bitmap_properties(true)))?;
                self.views =
                    Some(Target { target_view: target_view.unwrap(), bitmap, width: self.width, height: self.height });
            }
        }
        Ok(self.views.clone().unwrap())
    }

    pub fn present(&self) -> windows::core::HRESULT {
        unsafe { self.swapchain.Present(0, DXGI_PRESENT(0)) }
    }
}
