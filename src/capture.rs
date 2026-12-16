// physical screen pixels
use windows::core::BOOL;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::image::{Image, ALPHA, BYTES_PER_PIXEL, RGB_BYTES_PER_PIXEL};
use crate::system::{from_wide, process_name, BASE_DPI};

/// PW_RENDERFULLCONTENT
const RENDER_FULL_CONTENT: u32 = 2;
const MIN_WINDOW_SIDE: i32 = 8;
const CURSOR_AREA: u32 = 128;

#[derive(Clone, Debug)]
pub struct Monitor {
    pub rect: RECT,
    pub work: RECT,
    pub scale: f32,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct WindowInfo {
    pub hwnd: HWND,
    pub rect: RECT,
    pub title: String,
    pub app: String,
}

pub struct Frozen {
    pub origin: POINT,
    pub image: Image,
    pub monitors: Vec<Monitor>,
    pub windows: Vec<WindowInfo>,
    pub foreground: Option<WindowInfo>,
    pub cursor: POINT,
}

pub fn contains(area: &RECT, x: i32, y: i32) -> bool {
    x >= area.left && x < area.right && y >= area.top && y < area.bottom
}

pub fn intersect(first: &RECT, second: &RECT) -> RECT {
    RECT {
        left: first.left.max(second.left),
        top: first.top.max(second.top),
        right: first.right.min(second.right),
        bottom: first.bottom.min(second.bottom),
    }
}

pub fn is_empty(area: &RECT) -> bool {
    area.right <= area.left || area.bottom <= area.top
}

pub fn virtual_screen() -> RECT {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        RECT {
            left: x,
            top: y,
            right: x + GetSystemMetrics(SM_CXVIRTUALSCREEN),
            bottom: y + GetSystemMetrics(SM_CYVIRTUALSCREEN),
        }
    }
}

/// parts off every monitor come out black
pub fn grab_rect(area: &RECT) -> Option<Image> {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 {
        return None;
    }
    #[cfg(feature = "preview")]
    if crate::window::headless() {
        return Some(crate::app::preview::desktop(area));
    }
    unsafe {
        // CAPTUREBLT includes layered windows
        let mut image = paint_bitmap(width, height, None, |device_context, screen| {
            BitBlt(device_context, 0, 0, width, height, Some(screen), area.left, area.top, SRCCOPY | CAPTUREBLT).is_ok()
        })?;
        image.set_opaque();
        Some(image)
    }
}

pub fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

unsafe fn paint_bitmap(
    width: i32,
    height: i32,
    start: Option<&Image>,
    paint: impl FnOnce(HDC, HDC) -> bool,
) -> Option<Image> {
    let screen = GetDC(None);
    let device_context = CreateCompatibleDC(Some(screen));
    let mut bits = std::ptr::null_mut();
    let mut painted = None;
    let info = bitmap_info(width, height);
    if let Ok(bitmap) = CreateDIBSection(Some(device_context), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
        let old = SelectObject(device_context, bitmap.into());
        if let Some(start) = start {
            std::ptr::copy_nonoverlapping(start.pixels.as_ptr(), bits as *mut u8, start.pixels.len());
        }
        let ok = paint(device_context, screen);
        let _ = GdiFlush();
        if ok {
            let mut image = Image::new(width as u32, height as u32);
            std::ptr::copy_nonoverlapping(bits as *const u8, image.pixels.as_mut_ptr(), image.pixels.len());
            painted = Some(image);
        }
        SelectObject(device_context, old);
        let _ = DeleteObject(bitmap.into());
    }
    let _ = DeleteDC(device_context);
    ReleaseDC(None, screen);
    painted
}

pub fn monitors() -> Vec<Monitor> {
    let mut found: Vec<Monitor> = Vec::new();
    unsafe {
        let _ =
            EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut found as *mut Vec<Monitor> as isize));
    }
    found
}

unsafe extern "system" fn collect_monitor(monitor: HMONITOR, _: HDC, _: *mut RECT, list: LPARAM) -> BOOL {
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(monitor, &mut info).as_bool() {
        let (mut dpi_x, mut dpi_y) = (BASE_DPI as u32, BASE_DPI as u32);
        let _ = windows::Win32::UI::HiDpi::GetDpiForMonitor(
            monitor,
            windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
            &mut dpi_x,
            &mut dpi_y,
        );
        (*(list.0 as *mut Vec<Monitor>)).push(Monitor {
            rect: info.rcMonitor,
            work: info.rcWork,
            scale: dpi_x as f32 / BASE_DPI,
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    true.into()
}

pub fn monitor_at(monitors: &[Monitor], x: i32, y: i32) -> Option<&Monitor> {
    monitors
        .iter()
        .find(|monitor| contains(&monitor.rect, x, y))
        .or_else(|| monitors.iter().find(|monitor| monitor.primary))
        .or(monitors.first())
}

pub fn cursor_position() -> POINT {
    let mut cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut cursor);
    }
    cursor
}

/// front to back, without ours
pub fn windows() -> Vec<WindowInfo> {
    let mut found: Vec<WindowInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect_window), LPARAM(&mut found as *mut Vec<WindowInfo> as isize));
    }
    found
}

unsafe extern "system" fn collect_window(hwnd: HWND, list: LPARAM) -> BOOL {
    if let Some(window) = window_info(hwnd, true) {
        (*(list.0 as *mut Vec<WindowInfo>)).push(window);
    }
    true.into()
}

pub fn window_info(hwnd: HWND, filter: bool) -> Option<WindowInfo> {
    const CLASS_CAPACITY: usize = 64;
    const TITLE_CAPACITY: usize = 256;
    unsafe {
        if filter {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return None;
            }
            // skip click-through overlays
            let extended_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if extended_style & WS_EX_TRANSPARENT.0 != 0 {
                return None;
            }
            let mut cloaked = 0u32;
            let _ =
                DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut _, size_of::<u32>() as u32);
            if cloaked != 0 {
                return None;
            }
        }
        let mut process_id = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut process_id));
        if filter && process_id == GetCurrentProcessId() {
            return None;
        }
        let mut class = [0u16; CLASS_CAPACITY];
        let length = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..length]);
        // the desktop falls through to the monitor
        if filter && (class == "Progman" || class == "WorkerW") {
            return None;
        }
        let mut bounds = RECT::default();
        // without the invisible resize border
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut bounds as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_err()
        {
            let _ = GetWindowRect(hwnd, &mut bounds);
        }
        if filter && (bounds.right - bounds.left <= MIN_WINDOW_SIDE || bounds.bottom - bounds.top <= MIN_WINDOW_SIDE) {
            return None;
        }
        let mut title = [0u16; TITLE_CAPACITY];
        let title_length = GetWindowTextW(hwnd, &mut title) as usize;
        Some(WindowInfo { hwnd, rect: bounds, title: from_wide(&title[..title_length]), app: process_name(process_id) })
    }
}

pub fn freeze(include_cursor: bool) -> Option<Frozen> {
    let desktop = virtual_screen();
    let cursor = cursor_position();
    let mut image = grab_rect(&desktop)?;
    if include_cursor {
        draw_cursor(&mut image, desktop.left, desktop.top);
    }
    let foreground = unsafe { window_info(GetForegroundWindow(), false) };
    Some(Frozen {
        origin: POINT { x: desktop.left, y: desktop.top },
        image,
        monitors: monitors(),
        windows: windows(),
        foreground,
        cursor,
    })
}

pub fn draw_cursor(image: &mut Image, origin_x: i32, origin_y: i32) {
    unsafe {
        let mut cursor_info = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut cursor_info).is_err()
            || cursor_info.flags.0 & CURSOR_SHOWING.0 == 0
            || cursor_info.hCursor.is_invalid()
        {
            return;
        }
        let mut icon_info = ICONINFO::default();
        if GetIconInfo(HICON(cursor_info.hCursor.0), &mut icon_info).is_err() {
            return;
        }
        let x = cursor_info.ptScreenPos.x - icon_info.xHotspot as i32 - origin_x;
        let y = cursor_info.ptScreenPos.y - icon_info.yHotspot as i32 - origin_y;
        if !icon_info.hbmColor.is_invalid() {
            let _ = DeleteObject(icon_info.hbmColor.into());
        }
        if !icon_info.hbmMask.is_invalid() {
            let _ = DeleteObject(icon_info.hbmMask.into());
        }
        let size = CURSOR_AREA;
        let spot = image.crop(x, y, size, size);
        let Some(drawn) = paint_bitmap(size as i32, size as i32, Some(&spot), |device_context, _| {
            let cursor = HICON(cursor_info.hCursor.0);
            DrawIconEx(device_context, 0, 0, cursor, 0, 0, 0, None, DI_NORMAL | DI_DEFAULTSIZE).is_ok()
        }) else {
            return;
        };
        for row in 0..size as i32 {
            let at_y = y + row;
            if at_y < 0 || at_y >= image.height as i32 {
                continue;
            }
            for column in 0..size as i32 {
                let at_x = x + column;
                if at_x < 0 || at_x >= image.width as i32 {
                    continue;
                }
                let source_index = (row as usize * size as usize + column as usize) * BYTES_PER_PIXEL;
                let target_index = (at_y as usize * image.width as usize + at_x as usize) * BYTES_PER_PIXEL;
                image.pixels[target_index..target_index + RGB_BYTES_PER_PIXEL]
                    .copy_from_slice(&drawn.pixels[source_index..source_index + RGB_BYTES_PER_PIXEL]);
                image.pixels[target_index + ALPHA] = 255;
            }
        }
    }
}

pub fn print_window(window: &WindowInfo) -> Option<Image> {
    unsafe {
        let mut full = RECT::default();
        GetWindowRect(window.hwnd, &mut full).ok()?;
        let (full_width, full_height) = (full.right - full.left, full.bottom - full.top);
        if full_width <= 0 || full_height <= 0 {
            return None;
        }
        let mut image = paint_bitmap(full_width, full_height, None, |device_context, _| {
            PrintWindow(window.hwnd, device_context, PRINT_WINDOW_FLAGS(RENDER_FULL_CONTENT)).as_bool()
        })?;
        image.set_opaque();
        Some(image.crop(
            window.rect.left - full.left,
            window.rect.top - full.top,
            (window.rect.right - window.rect.left) as u32,
            (window.rect.bottom - window.rect.top) as u32,
        ))
    }
}
