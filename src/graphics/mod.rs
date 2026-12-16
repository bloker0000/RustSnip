pub mod painter;
pub mod surface;
pub mod text;
pub mod texture;

use std::cell::RefCell;
use std::rc::Rc;

use windows::core::{Interface, Result, PCSTR};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::Fxc::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::*;

use crate::geometry::{Float4, FLOAT4_ZERO};

pub const QUAD_VERTICES: u32 = 4;
pub const SAMPLER_SLOTS: usize = 3;
const SHADERS: &str = include_str!("shaders.hlsl");

/// must match cbuffer Draw in shaders.hlsl
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DrawConstants {
    pub view: Float4,
    pub rect: Float4,
    pub source: Float4,
    pub color: Float4,
    pub color2: Float4,
    pub shape: Float4,
    pub shadow: Float4,
    pub hole: Float4,
    pub hole2: Float4,
    pub clip: Float4,
    pub glass_a: Float4,
    pub glass_b: Float4,
    pub glass_c: Float4,
    pub glass_d: Float4,
    pub tint: Float4,
    pub backdrop: Float4,
    pub extra: Float4,
}

pub struct Shaders {
    pub vertex: ID3D11VertexShader,
    pub shape: ID3D11PixelShader,
    pub image: ID3D11PixelShader,
    pub glass: ID3D11PixelShader,
    pub lens: ID3D11PixelShader,
    pub downsample: ID3D11PixelShader,
}

pub struct Graphics {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub dxgi_factory: IDXGIFactory2,
    pub d2d_factory: ID2D1Factory1,
    pub d2d: ID2D1DeviceContext,
    pub dcomp: IDCompositionDevice,
    pub brush: ID2D1SolidColorBrush,
    pub shaders: Shaders,
    pub constants: ID3D11Buffer,
    pub sampler_linear: ID3D11SamplerState,
    pub sampler_point: ID3D11SamplerState,
    pub sampler_anisotropic: ID3D11SamplerState,
    pub blend_over: ID3D11BlendState,
    pub blend_copy: ID3D11BlendState,
    pub rasterizer: ID3D11RasterizerState,
    pub round_stroke: ID2D1StrokeStyle,
    pub text: text::Text,
}

thread_local! {
    static GRAPHICS: RefCell<Option<Rc<Graphics>>> = const { RefCell::new(None) };
}

pub fn graphics() -> Rc<Graphics> {
    GRAPHICS.with(|slot| slot.borrow().clone()).expect("the gpu device is made at start")
}

pub fn initialize() -> Result<()> {
    let graphics = Rc::new(Graphics::new()?);
    GRAPHICS.with(|slot| *slot.borrow_mut() = Some(graphics));
    Ok(())
}

pub fn release() {
    GRAPHICS.with(|slot| *slot.borrow_mut() = None);
}

fn compile(entry: &str, target: &str) -> Result<Vec<u8>> {
    let entry = format!("{entry}\0");
    let target = format!("{target}\0");
    let mut code = None;
    let mut errors = None;
    let result = unsafe {
        D3DCompile(
            SHADERS.as_ptr().cast(),
            SHADERS.len(),
            PCSTR(c"shaders.hlsl".as_ptr().cast()),
            None,
            None,
            PCSTR(entry.as_ptr()),
            PCSTR(target.as_ptr()),
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = result {
        let message = errors.map(|blob| unsafe { blob_bytes(&blob) }).unwrap_or_default();
        crate::system::log(&format!("shader {entry} failed: {}", String::from_utf8_lossy(&message)));
        return Err(error);
    }
    Ok(unsafe { blob_bytes(code.as_ref().unwrap()) })
}

unsafe fn blob_bytes(blob: &ID3DBlob) -> Vec<u8> {
    std::slice::from_raw_parts(blob.GetBufferPointer() as *const u8, blob.GetBufferSize()).to_vec()
}

fn create_device() -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((device.unwrap(), context.unwrap()))
}

fn round_stroke_style(factory: &ID2D1Factory1) -> Result<ID2D1StrokeStyle> {
    let style = unsafe {
        factory.CreateStrokeStyle(
            &D2D1_STROKE_STYLE_PROPERTIES1 {
                transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            },
            None,
        )?
    };
    Ok(style.into())
}

impl Shaders {
    fn new(device: &ID3D11Device) -> Result<Shaders> {
        let vertex_code = compile("VSQuad", "vs_5_0")?;
        let mut vertex_shader = None;
        unsafe { device.CreateVertexShader(&vertex_code, None, Some(&mut vertex_shader))? };
        Ok(Shaders {
            vertex: vertex_shader.unwrap(),
            shape: pixel_shader(device, "PSShape")?,
            image: pixel_shader(device, "PSImage")?,
            glass: pixel_shader(device, "PSGlass")?,
            lens: pixel_shader(device, "PSLens")?,
            downsample: pixel_shader(device, "PSDownsample")?,
        })
    }
}

fn pixel_shader(device: &ID3D11Device, entry: &str) -> Result<ID3D11PixelShader> {
    let code = compile(entry, "ps_5_0")?;
    let mut shader = None;
    unsafe { device.CreatePixelShader(&code, None, Some(&mut shader))? };
    Ok(shader.unwrap())
}

fn constant_buffer(device: &ID3D11Device) -> Result<ID3D11Buffer> {
    let mut buffer = None;
    unsafe {
        device.CreateBuffer(
            &D3D11_BUFFER_DESC {
                ByteWidth: std::mem::size_of::<DrawConstants>() as u32,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                MiscFlags: 0,
                StructureByteStride: 0,
            },
            None,
            Some(&mut buffer),
        )?;
    }
    Ok(buffer.unwrap())
}

fn sampler_state(device: &ID3D11Device, filter: D3D11_FILTER, anisotropy: u32) -> Result<ID3D11SamplerState> {
    let mut state = None;
    unsafe {
        device.CreateSamplerState(
            &D3D11_SAMPLER_DESC {
                Filter: filter,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MipLODBias: 0.0,
                MaxAnisotropy: anisotropy,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                BorderColor: FLOAT4_ZERO,
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
            },
            Some(&mut state),
        )?;
    }
    Ok(state.unwrap())
}

fn rasterizer_state(device: &ID3D11Device) -> Result<ID3D11RasterizerState> {
    let mut state = None;
    unsafe {
        device.CreateRasterizerState(
            &D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                FrontCounterClockwise: false.into(),
                DepthBias: 0,
                DepthBiasClamp: 0.0,
                SlopeScaledDepthBias: 0.0,
                DepthClipEnable: true.into(),
                ScissorEnable: true.into(),
                MultisampleEnable: false.into(),
                AntialiasedLineEnable: false.into(),
            },
            Some(&mut state),
        )?;
    }
    Ok(state.unwrap())
}

fn blend_state(device: &ID3D11Device, enable: bool) -> Result<ID3D11BlendState> {
    let target = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: enable.into(),
        SrcBlend: D3D11_BLEND_ONE,
        DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ONE,
        DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
    };
    let mut state = None;
    unsafe {
        device.CreateBlendState(
            &D3D11_BLEND_DESC {
                AlphaToCoverageEnable: false.into(),
                IndependentBlendEnable: false.into(),
                RenderTarget: [target; D3D11_SIMULTANEOUS_RENDER_TARGET_COUNT as usize],
            },
            Some(&mut state),
        )?;
    }
    Ok(state.unwrap())
}

impl Graphics {
    fn new() -> Result<Graphics> {
        unsafe {
            let (device, context) = create_device()?;
            let dxgi_device: IDXGIDevice = device.cast()?;
            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(Default::default())?;

            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let d2d_device = d2d_factory.CreateDevice(&dxgi_device)?;
            let d2d = d2d_device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            d2d.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let brush = d2d.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
            let round_stroke = round_stroke_style(&d2d_factory)?;

            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi_device)?;

            let shaders = Shaders::new(&device)?;
            let constants = constant_buffer(&device)?;
            let sampler_linear = sampler_state(&device, D3D11_FILTER_MIN_MAG_MIP_LINEAR, 1)?;
            let sampler_point = sampler_state(&device, D3D11_FILTER_MIN_MAG_MIP_POINT, 1)?;
            let sampler_anisotropic = sampler_state(&device, D3D11_FILTER_ANISOTROPIC, D3D11_MAX_MAXANISOTROPY)?;
            let rasterizer = rasterizer_state(&device)?;
            let blend_over = blend_state(&device, true)?;
            let blend_copy = blend_state(&device, false)?;
            Ok(Graphics {
                text: text::Text::new(dwrite),
                device,
                context,
                dxgi_factory,
                d2d_factory,
                d2d,
                dcomp,
                brush,
                shaders,
                constants,
                sampler_linear,
                sampler_point,
                sampler_anisotropic,
                blend_over,
                blend_copy,
                rasterizer,
                round_stroke,
            })
        }
    }

    pub fn set_constants(&self, constants: &DrawConstants) {
        unsafe {
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            if self.context.Map(&self.constants, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped)).is_ok() {
                std::ptr::copy_nonoverlapping(constants as *const DrawConstants, mapped.pData as *mut DrawConstants, 1);
                self.context.Unmap(&self.constants, 0);
            }
        }
    }

    pub fn samplers(&self) -> [Option<ID3D11SamplerState>; SAMPLER_SLOTS] {
        [Some(self.sampler_linear.clone()), Some(self.sampler_point.clone()), Some(self.sampler_anisotropic.clone())]
    }

    /// direct2d leaves its own state behind
    pub fn bind_pipeline(&self, target_view: &ID3D11RenderTargetView, width: u32, height: u32) {
        unsafe {
            let context = &self.context;
            context.OMSetRenderTargets(Some(&[Some(target_view.clone())]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: width as f32,
                Height: height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]));
            context.RSSetState(&self.rasterizer);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            context.IASetInputLayout(None);
            context.VSSetShader(&self.shaders.vertex, None);
            context.VSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetConstantBuffers(0, Some(&[Some(self.constants.clone())]));
            context.PSSetSamplers(0, Some(&self.samplers()));
            context.OMSetBlendState(&self.blend_over, None, 0xffff_ffff);
        }
    }
}
