// never use delayed rendering here
use std::mem::{offset_of, size_of};
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::BI_BITFIELDS;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Threading::Sleep;
use windows::Win32::UI::Shell::DROPFILES;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use crate::image::{dib, ALPHA, BYTES_PER_PIXEL, RGB_BYTES_PER_PIXEL};
use crate::system::{process_name, wide};

const OPEN_ATTEMPTS: u32 = 100;
const OPEN_RETRY_MILLISECONDS: u32 = 20;

static OWNER: AtomicIsize = AtomicIsize::new(0);

pub fn set_owner(hwnd: HWND) {
    OWNER.store(hwnd.0 as isize, Ordering::Relaxed);
}

fn owner() -> HWND {
    HWND(OWNER.load(Ordering::Relaxed) as *mut _)
}

unsafe fn open() -> bool {
    for _ in 0..OPEN_ATTEMPTS {
        if OpenClipboard(Some(owner())).is_ok() {
            return true;
        }
        Sleep(OPEN_RETRY_MILLISECONDS);
    }
    false
}

unsafe fn put(format: u32, data: &[u8]) -> bool {
    let Ok(memory) = GlobalAlloc(GMEM_MOVEABLE, data.len()) else { return false };
    let target = GlobalLock(memory);
    if target.is_null() {
        let _ = GlobalFree(Some(memory));
        return false;
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), target as *mut u8, data.len());
    let _ = GlobalUnlock(memory);
    if SetClipboardData(format, Some(HANDLE(memory.0))).is_err() {
        let _ = GlobalFree(Some(memory));
        return false;
    }
    true
}

fn holder() -> String {
    unsafe {
        let Ok(window) = GetOpenClipboardWindow() else {
            return "an app without a window".into();
        };
        let mut process_id = 0;
        GetWindowThreadProcessId(window, Some(&mut process_id));
        let name = process_name(process_id);
        if name.is_empty() {
            format!("pid {process_id}")
        } else {
            format!("{name} (pid {process_id})")
        }
    }
}

fn hdrop(path: &Path) -> Vec<u8> {
    // DROPFILES, then a double null terminated wide list
    const HEADER_SIZE: usize = size_of::<DROPFILES>();
    const FILES_AT: usize = offset_of!(DROPFILES, pFiles);
    const WIDE_AT: usize = offset_of!(DROPFILES, fWide);
    const FIELD_SIZE: usize = size_of::<u32>();
    let mut data = vec![0u8; HEADER_SIZE];
    data[FILES_AT..FILES_AT + FIELD_SIZE].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
    data[WIDE_AT..WIDE_AT + FIELD_SIZE].copy_from_slice(&1u32.to_le_bytes());
    for unit in path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]) {
        data.extend_from_slice(&unit.to_le_bytes());
    }
    data
}

pub fn set_image(png: &[u8], dib: &[u8], file: Option<&Path>) -> Result<(), String> {
    if crate::window::headless() {
        return Ok(());
    }
    unsafe {
        if !open() {
            return Err(format!("clipboard is held by {}", holder()));
        }
        let _ = EmptyClipboard();
        let png_format = RegisterClipboardFormatW(PCWSTR(wide("PNG").as_ptr()));
        let mut stored = put(png_format, png) && put(CF_DIB.0 as u32, dib);
        if let Some(path) = file {
            stored &= put(CF_HDROP.0 as u32, &hdrop(path));
        }
        let _ = CloseClipboard();
        if stored {
            Ok(())
        } else {
            Err("windows refused the image".into())
        }
    }
}

pub fn set_text(text: &str) -> bool {
    if crate::window::headless() {
        return true;
    }
    unsafe {
        if !open() {
            return false;
        }
        let _ = EmptyClipboard();
        let units: Vec<u8> =
            text.encode_utf16().chain(std::iter::once(0)).flat_map(|unit| unit.to_le_bytes()).collect();
        let ok = put(CF_UNICODETEXT.0 as u32, &units);
        let _ = CloseClipboard();
        ok
    }
}

pub fn get_text() -> Option<String> {
    unsafe {
        if !open() {
            return None;
        }
        let mut out = None;
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let memory = HGLOBAL(handle.0);
            let pointer = GlobalLock(memory) as *const u16;
            if !pointer.is_null() {
                let mut length = 0;
                while *pointer.add(length) != 0 {
                    length += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length)));
                let _ = GlobalUnlock(memory);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

pub fn get_image() -> Option<crate::image::Image> {
    unsafe {
        if !open() {
            return None;
        }
        let png_format = RegisterClipboardFormatW(PCWSTR(wide("PNG").as_ptr()));
        let read = |format: u32| -> Option<Vec<u8>> {
            let handle = GetClipboardData(format).ok()?;
            let memory = HGLOBAL(handle.0);
            let size = GlobalSize(memory);
            let pointer = GlobalLock(memory) as *const u8;
            if pointer.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(pointer, size).to_vec();
            let _ = GlobalUnlock(memory);
            Some(data)
        };
        let png = read(png_format);
        let dib = if png.is_none() { read(CF_DIB.0 as u32) } else { None };
        let _ = CloseClipboard();
        if let Some(png) = png {
            return crate::image::decode_png(&png).ok();
        }
        decode_dib(&dib?)
    }
}

fn decode_dib(bytes: &[u8]) -> Option<crate::image::Image> {
    const RGB_BITS: u16 = 24;
    const RGBA_BITS: u16 = 32;
    // BI_BITFIELDS adds three masks
    const MASKS_SIZE: usize = 3 * dib::FIELD_SIZE;
    let u32_at = |offset: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(offset..offset + dib::FIELD_SIZE)?.try_into().ok()?))
    };
    let header = u32_at(0)? as usize;
    let width = u32_at(dib::WIDTH_AT)? as i32;
    let height = u32_at(dib::HEIGHT_AT)? as i32;
    let bits = u16::from_le_bytes(bytes.get(dib::BIT_COUNT_AT..dib::BIT_COUNT_AT + size_of::<u16>())?.try_into().ok()?);
    let compression = u32_at(dib::COMPRESSION_AT)?;
    if width <= 0 || height == 0 || !(bits == RGB_BITS || bits == RGBA_BITS) {
        return None;
    }
    let masks = if compression == BI_BITFIELDS.0 && header == dib::HEADER_SIZE { MASKS_SIZE } else { 0 };
    let start = header + masks;
    let (absolute_width, absolute_height) = (width as usize, height.unsigned_abs() as usize);
    let stride = (absolute_width * bits as usize / u8::BITS as usize + dib::WORD_MASK) & !dib::WORD_MASK;
    let mut image = crate::image::Image::new(absolute_width as u32, absolute_height as u32);
    for y in 0..absolute_height {
        let source_row = if height > 0 { absolute_height - 1 - y } else { y };
        let row = bytes.get(
            start + source_row * stride
                ..start + source_row * stride + absolute_width * bits as usize / u8::BITS as usize,
        )?;
        for x in 0..absolute_width {
            let index = (y * absolute_width + x) * BYTES_PER_PIXEL;
            let color = index..index + RGB_BYTES_PER_PIXEL;
            if bits == RGBA_BITS {
                let at = x * BYTES_PER_PIXEL;
                image.pixels[color].copy_from_slice(&row[at..at + RGB_BYTES_PER_PIXEL]);
            } else {
                let at = x * RGB_BYTES_PER_PIXEL;
                image.pixels[color].copy_from_slice(&row[at..at + RGB_BYTES_PER_PIXEL]);
            }
            image.pixels[index + ALPHA] = 255;
        }
    }
    Some(image)
}
