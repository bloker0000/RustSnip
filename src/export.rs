use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HWND};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{IPropertyBag2, PROPBAG2};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

use crate::image::{dib, encode_png, Image, BYTES_PER_PIXEL, RGB_BYTES_PER_PIXEL};
use crate::settings::{ImageFormat, PngLevel, Settings};
use crate::system::{clean_file_name, LocalTime};

/// counted from 1
mod dialog_type {
    pub const PNG: u32 = 1;
    pub const JPEG: u32 = 2;
    pub const BMP: u32 = 3;
    pub const TIFF: u32 = 4;
}

#[derive(Clone, Debug, Default)]
pub struct SnipInfo {
    pub time: LocalTime,
    pub width: u32,
    pub height: u32,
    pub app: String,
    pub title: String,
}

pub fn file_name(pattern: &str, info: &SnipInfo) -> String {
    let time = &info.time;
    let app = info.app.trim_end_matches(".exe").trim_end_matches(".EXE");
    let name = pattern
        .replace("{date}", &format!("{:04}-{:02}-{:02}", time.year, time.month, time.day))
        .replace("{time}", &format!("{:02}.{:02}.{:02}", time.hour, time.minute, time.second))
        .replace("{yyyy}", &format!("{:04}", time.year))
        .replace("{MM}", &format!("{:02}", time.month))
        .replace("{dd}", &format!("{:02}", time.day))
        .replace("{HH}", &format!("{:02}", time.hour))
        .replace("{mm}", &format!("{:02}", time.minute))
        .replace("{ss}", &format!("{:02}", time.second))
        .replace("{app}", if app.is_empty() { "Desktop" } else { app })
        .replace("{title}", &info.title)
        .replace("{w}", &info.width.to_string())
        .replace("{h}", &info.height.to_string());
    clean_file_name(&name)
}

pub fn unique_path(folder: &Path, name: &str, extension: &str) -> PathBuf {
    let first = folder.join(format!("{name}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2..10_000)
        .map(|number| folder.join(format!("{name} ({number}).{extension}")))
        .find(|candidate| !candidate.exists())
        .unwrap_or(first)
}

pub fn auto_save_path(settings: &Settings, info: &SnipInfo) -> PathBuf {
    let mut folder = settings.save_folder();
    if settings.month_folders {
        folder = folder.join(format!("{:04}-{:02}", info.time.year, info.time.month));
    }
    unique_path(&folder, &file_name(&settings.file_name, info), settings.format.extension())
}

pub fn save(image: &Image, path: &Path, format: ImageFormat, quality: u32, level: PngLevel) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| format!("can't make {}: {error}", folder.display()))?;
    }
    match format {
        ImageFormat::Png => {
            let bytes = encode_png(image, level)?;
            std::fs::write(path, bytes).map_err(|error| error.to_string())
        }
        _ => wic_save(image, path, format, quality).map_err(|error| error.to_string()),
    }
}

fn wic_save(image: &Image, path: &Path, format: ImageFormat, quality: u32) -> windows::core::Result<()> {
    const WORD_MASK: u32 = dib::WORD_MASK as u32;
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let stream = factory.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)?;
        let container = match format {
            ImageFormat::Jpeg => GUID_ContainerFormatJpeg,
            ImageFormat::Bmp => GUID_ContainerFormatBmp,
            _ => GUID_ContainerFormatTiff,
        };
        let encoder = factory.CreateEncoder(&container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut properties: Option<IPropertyBag2> = None;
        encoder.CreateNewFrame(&mut frame, &mut properties)?;
        let frame = frame.unwrap();
        if format == ImageFormat::Jpeg {
            if let Some(property_bag) = &properties {
                let name = HSTRING::from("ImageQuality");
                let property =
                    PROPBAG2 { pstrName: windows::core::PWSTR(name.as_ptr() as *mut _), ..Default::default() };
                let value = VARIANT::from(quality as f32 / 100.0);
                let _ = property_bag.Write(1, &property, &value);
            }
        }
        frame.Initialize(properties.as_ref())?;
        frame.SetSize(image.width, image.height)?;
        let alpha = format == ImageFormat::Tiff && !image.is_opaque();
        let mut pixel_format = if alpha { GUID_WICPixelFormat32bppBGRA } else { GUID_WICPixelFormat24bppBGR };
        frame.SetPixelFormat(&mut pixel_format)?;
        let (data, stride) = if pixel_format == GUID_WICPixelFormat32bppBGRA {
            let rgba = image.to_rgba();
            (
                rgba.as_chunks::<BYTES_PER_PIXEL>()
                    .0
                    .iter()
                    .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
                    .collect::<Vec<u8>>(),
                image.width * BYTES_PER_PIXEL as u32,
            )
        } else {
            let rgb = image.to_rgb();
            let stride = (image.width * RGB_BYTES_PER_PIXEL as u32 + WORD_MASK) & !WORD_MASK;
            let mut out = vec![0u8; (stride * image.height) as usize];
            for y in 0..image.height as usize {
                for x in 0..image.width as usize {
                    let source_index = (y * image.width as usize + x) * RGB_BYTES_PER_PIXEL;
                    let target_index = y * stride as usize + x * RGB_BYTES_PER_PIXEL;
                    out[target_index..target_index + RGB_BYTES_PER_PIXEL].copy_from_slice(&[
                        rgb[source_index + 2],
                        rgb[source_index + 1],
                        rgb[source_index],
                    ]);
                }
            }
            (out, stride)
        };
        frame.WritePixels(image.height, stride, &data)?;
        frame.Commit()?;
        encoder.Commit()?;
        stream.Commit(STGC_DEFAULT)?;
    }
    Ok(())
}

pub fn load_image(path: &Path) -> Result<Image, String> {
    wic_load(path).map_err(|error| error.to_string())
}

fn wic_load(path: &Path) -> windows::core::Result<Image> {
    unsafe {
        let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            &HSTRING::from(path.as_os_str()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let converted = WICConvertBitmapSource(&GUID_WICPixelFormat32bppPBGRA, &decoder.GetFrame(0)?)?;
        let (mut width, mut height) = (0, 0);
        converted.GetSize(&mut width, &mut height)?;
        let mut image = Image::new(width, height);
        converted.CopyPixels(std::ptr::null(), width * BYTES_PER_PIXEL as u32, &mut image.pixels)?;
        Ok(image)
    }
}

fn set_types(dialog: &IFileDialog, types: &[(&str, &str)]) {
    let wide: Vec<(Vec<u16>, Vec<u16>)> =
        types.iter().map(|(name, pattern)| (crate::system::wide(name), crate::system::wide(pattern))).collect();
    let specs: Vec<COMDLG_FILTERSPEC> = wide
        .iter()
        .map(|(name, pattern)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) })
        .collect();
    let _ = unsafe { dialog.SetFileTypes(&specs) };
}

fn set_folder(dialog: &IFileDialog, folder: &Path) {
    unsafe {
        if let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder.as_os_str()), None) {
            let _ = dialog.SetFolder(&item);
        }
    }
}

fn show(dialog: &IFileDialog, owner: HWND) -> Option<PathBuf> {
    unsafe {
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let display = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = PathBuf::from(display.to_string().ok()?);
        CoTaskMemFree(Some(display.0 as *const _));
        Some(path)
    }
}

fn open_dialog() -> Option<IFileOpenDialog> {
    unsafe { CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok() }
}

pub fn save_dialog(owner: HWND, folder: &Path, name: &str, format: ImageFormat) -> Option<(PathBuf, ImageFormat)> {
    unsafe {
        let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        set_types(
            &dialog,
            &[
                ("PNG image", "*.png"),
                ("JPEG image", "*.jpg;*.jpeg"),
                ("Bitmap", "*.bmp"),
                ("TIFF image", "*.tif;*.tiff"),
            ],
        );
        let index = match format {
            ImageFormat::Png => dialog_type::PNG,
            ImageFormat::Jpeg => dialog_type::JPEG,
            ImageFormat::Bmp => dialog_type::BMP,
            ImageFormat::Tiff => dialog_type::TIFF,
        };
        let _ = dialog.SetFileTypeIndex(index);
        let _ = dialog.SetDefaultExtension(&HSTRING::from(format.extension()));
        let _ = dialog.SetFileName(&HSTRING::from(name));
        let _ = std::fs::create_dir_all(folder);
        set_folder(&dialog, folder);
        let _ = dialog.SetOptions(dialog.GetOptions().unwrap_or_default() | FOS_OVERWRITEPROMPT | FOS_FORCEFILESYSTEM);
        let path = show(&dialog, owner)?;
        let chosen = match dialog.GetFileTypeIndex().unwrap_or(dialog_type::PNG) {
            dialog_type::JPEG => ImageFormat::Jpeg,
            dialog_type::BMP => ImageFormat::Bmp,
            dialog_type::TIFF => ImageFormat::Tiff,
            _ => ImageFormat::Png,
        };
        let by_extension = ImageFormat::from_path(&path);
        let has_extension = path.extension().is_some();
        Some((path, if has_extension { by_extension } else { chosen }))
    }
}

pub fn folder_dialog(owner: HWND, start: &Path) -> Option<PathBuf> {
    let dialog = open_dialog()?;
    unsafe {
        let _ = dialog.SetOptions(dialog.GetOptions().unwrap_or_default() | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
    }
    set_folder(&dialog, start);
    show(&dialog, owner)
}

pub fn executable_dialog(owner: HWND) -> Option<PathBuf> {
    let dialog = open_dialog()?;
    set_types(&dialog, &[("Programs", "*.exe")]);
    show(&dialog, owner)
}

pub fn image_dialog(owner: HWND, current: &Path) -> Option<PathBuf> {
    let dialog = open_dialog()?;
    set_types(
        &dialog,
        &[("Images", "*.png;*.jpg;*.jpeg;*.bmp;*.gif;*.ico;*.tif;*.tiff;*.webp;*.heic"), ("All files", "*.*")],
    );
    if let Some(folder) = current.parent().filter(|folder| folder.is_dir()) {
        set_folder(&dialog, folder);
    }
    show(&dialog, owner)
}
