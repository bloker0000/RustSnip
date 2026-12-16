// the window procedure only queues events
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::bitmap_info;
use crate::geometry::*;
use crate::graphics::painter::{Painter, Target};
use crate::graphics::surface::Surface;
use crate::graphics::texture::Texture;
use crate::graphics::{graphics, Graphics};
use crate::image::BYTES_PER_PIXEL;
use crate::system::{wide, BASE_DPI};
use crate::ui::theme::Theme;
use crate::ui::{Cursor, Hit, Input, Key, Modifiers, Ui, UiState, MOUSE_BUTTON_COUNT};

pub const CLASS: PCWSTR = w!("RustSnip.Window");
const MODAL_TIMER: usize = 0x5253;
const MOUSE_BUTTONS: usize = 0x0001 | 0x0002 | 0x0010;
const BACKDROP_MARGIN: i32 = 64;

#[derive(Clone, Debug)]
pub enum Event {
    MouseMove(i32, i32),
    MouseLeave,
    Button { button: usize, down: bool, x: i32, y: i32 },
    Wheel { delta: f32, horizontal: bool },
    Key { virtual_key: u16, down: bool },
    Char(char),
    Focus(bool),
    Resized,
    Moved,
    Dpi,
    Close,
    SizeMove(bool),
    Paint,
    App { message: u32, wparam: usize, lparam: isize },
}

pub struct Shared {
    pub regions: RefCell<Vec<(Rect, Hit)>>,
    pub resizable: Cell<bool>,
    pub cursor: Cell<Cursor>,
    pub min_pixels: Cell<(i32, i32)>,
    pub keep_rect: Cell<bool>,
    pub no_activate: Cell<bool>,
    pub click_through: Cell<bool>,
    high_surrogate: Cell<u16>,
    tracking: Cell<bool>,
}

thread_local! {
    static EVENTS: RefCell<Vec<(HWND, Event)>> = const { RefCell::new(Vec::new()) };
    static SHARED: RefCell<HashMap<isize, Rc<Shared>>> = RefCell::new(HashMap::new());
    static MODAL_TICK: Cell<Option<fn()>> = const { Cell::new(None) };
}

#[cfg(feature = "preview")]
thread_local! {
    static HEADLESS: Cell<bool> = const { Cell::new(false) };
    static SNAPS: RefCell<HashMap<isize, crate::image::Image>> = RefCell::new(HashMap::new());
}

#[cfg(feature = "preview")]
pub fn set_headless(on: bool) {
    HEADLESS.with(|cell| cell.set(on));
}

#[cfg(feature = "preview")]
pub fn headless() -> bool {
    HEADLESS.with(|cell| cell.get())
}

#[cfg(not(feature = "preview"))]
pub const fn headless() -> bool {
    false
}

#[cfg(feature = "preview")]
pub fn snap(hwnd: HWND) -> Option<crate::image::Image> {
    SNAPS.with(|snaps| snaps.borrow().get(&(hwnd.0 as isize)).cloned())
}

#[cfg(feature = "preview")]
fn keep_snap(
    hwnd: HWND,
    graphics: &Graphics,
    target_view: &windows::Win32::Graphics::Direct3D11::ID3D11RenderTargetView,
    width: u32,
    height: u32,
) {
    use windows::core::Interface;
    let Ok(resource) = (unsafe { target_view.GetResource() }) else { return };
    let Ok(texture) = resource.cast::<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>() else { return };
    if let Ok(pixels) = crate::graphics::texture::read_texture(graphics, &texture, width, height) {
        SNAPS.with(|snaps| snaps.borrow_mut().insert(hwnd.0 as isize, crate::image::Image { width, height, pixels }));
    }
}

pub fn take_events() -> Vec<(HWND, Event)> {
    EVENTS.with(|events| std::mem::take(&mut *events.borrow_mut()))
}

fn push(hwnd: HWND, event: Event) {
    EVENTS.with(|events| events.borrow_mut().push((hwnd, event)));
}

pub fn set_modal_tick(tick: fn()) {
    MODAL_TICK.with(|cell| cell.set(Some(tick)));
}

fn shared_of(hwnd: HWND) -> Option<Rc<Shared>> {
    SHARED.with(|table| table.borrow().get(&(hwnd.0 as isize)).cloned())
}

pub fn register_class() {
    const BIG_ICON: i32 = 32;
    const SMALL_ICON: i32 = 16;
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hIcon: crate::tray::app_icon(BIG_ICON).unwrap_or_default(),
            hIconSm: crate::tray::app_icon(SMALL_ICON).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassExW(&class);
    }
}

pub fn low_word(value: isize) -> i32 {
    (value & 0xFFFF) as u16 as i16 as i32
}

pub fn high_word(value: isize) -> i32 {
    ((value >> u16::BITS) & 0xFFFF) as u16 as i16 as i32
}

fn frame_thickness(hwnd: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        GetSystemMetricsForDpi(SM_CXFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

pub fn message_window(title: &str) -> Result<HWND> {
    let title = wide(title);
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            GetModuleHandleW(None).ok().map(|module| module.into()),
            None,
        )
    }
}

pub fn is_maximized(hwnd: HWND) -> bool {
    unsafe { IsZoomed(hwnd).as_bool() }
}

unsafe extern "system" fn wndproc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let shared = shared_of(hwnd);
    let handled = match message {
        WM_NCHITTEST | WM_SETCURSOR | WM_MOUSEACTIVATE | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN
        | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_MOUSEWHEEL
        | WM_MOUSEHWHEEL => mouse_message(hwnd, shared.as_deref(), message, wparam, lparam),
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR | WM_SETFOCUS | WM_KILLFOCUS => {
            keyboard_message(hwnd, shared.as_deref(), message, wparam)
        }
        _ => window_message(hwnd, shared.as_deref(), message, wparam, lparam),
    };
    match handled {
        Some(result) => result,
        None => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn mouse_message(
    hwnd: HWND,
    shared: Option<&Shared>,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_NCHITTEST => {
            if let Some(shared) = shared {
                return Some(LRESULT(hit_test(hwnd, shared, low_word(lparam.0), high_word(lparam.0)) as isize));
            }
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Some(shared) = shared {
                    set_cursor(hwnd, shared.cursor.get());
                    return Some(LRESULT(1));
                }
            }
        }
        WM_MOUSEACTIVATE => {
            if shared.is_some_and(|shared| shared.no_activate.get()) {
                return Some(LRESULT(MA_NOACTIVATE as isize));
            }
        }
        WM_MOUSEMOVE => {
            if let Some(shared) = shared {
                if !shared.tracking.get() {
                    let mut tracking = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tracking);
                    shared.tracking.set(true);
                }
            }
            push(hwnd, Event::MouseMove(low_word(lparam.0), high_word(lparam.0)));
            return Some(LRESULT(0));
        }
        WM_MOUSELEAVE => {
            if let Some(shared) = shared {
                shared.tracking.set(false);
            }
            push(hwnd, Event::MouseLeave);
            return Some(LRESULT(0));
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_MBUTTONUP => {
            let (button, down) = match message {
                WM_LBUTTONDOWN => (0, true),
                WM_LBUTTONUP => (0, false),
                WM_RBUTTONDOWN => (1, true),
                WM_RBUTTONUP => (1, false),
                WM_MBUTTONDOWN => (2, true),
                _ => (2, false),
            };
            if down {
                SetCapture(hwnd);
            } else if wparam.0 & MOUSE_BUTTONS == 0 {
                let _ = ReleaseCapture();
            }
            push(hwnd, Event::Button { button, down, x: low_word(lparam.0), y: high_word(lparam.0) });
            return Some(LRESULT(0));
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = high_word(wparam.0 as isize) as f32 / WHEEL_DELTA as f32;
            push(hwnd, Event::Wheel { delta, horizontal: message == WM_MOUSEHWHEEL });
            return Some(LRESULT(0));
        }
        _ => {}
    }
    None
}

unsafe fn keyboard_message(hwnd: HWND, shared: Option<&Shared>, message: u32, wparam: WPARAM) -> Option<LRESULT> {
    match message {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
            let virtual_key = wparam.0 as u16;
            let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
            // alt+f4 and alt+space stay with windows
            let alt_system = message == WM_SYSKEYDOWN && (virtual_key == VK_F4.0 || virtual_key == VK_SPACE.0);
            if !alt_system {
                push(hwnd, Event::Key { virtual_key, down });
                if virtual_key != VK_MENU.0 && virtual_key != VK_F10.0 {
                    return Some(LRESULT(0));
                }
            }
        }
        WM_CHAR => {
            let unit = wparam.0 as u16;
            if let Some(shared) = shared {
                if (0xD800..0xDC00).contains(&unit) {
                    shared.high_surrogate.set(unit);
                    return Some(LRESULT(0));
                }
                let decoded = if (0xDC00..0xE000).contains(&unit) {
                    let high = shared.high_surrogate.replace(0);
                    char::decode_utf16([high, unit]).next().and_then(|result| result.ok())
                } else {
                    char::from_u32(unit as u32)
                };
                if let Some(character) = decoded {
                    push(hwnd, Event::Char(character));
                }
            }
            return Some(LRESULT(0));
        }
        WM_SYSCHAR => return Some(LRESULT(0)),
        WM_SETFOCUS | WM_KILLFOCUS => {
            push(hwnd, Event::Focus(message == WM_SETFOCUS));
        }
        _ => {}
    }
    None
}

unsafe fn window_message(
    hwnd: HWND,
    shared: Option<&Shared>,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    match message {
        WM_NCCALCSIZE if wparam.0 != 0 => {
            if is_maximized(hwnd) {
                let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                let frame = frame_thickness(hwnd);
                let proposed = &mut params.rgrc[0];
                proposed.left += frame;
                proposed.top += frame;
                proposed.right -= frame;
                proposed.bottom -= frame;
            }
            return Some(LRESULT(0));
        }
        WM_SIZE => push(hwnd, Event::Resized),
        WM_MOVE => push(hwnd, Event::Moved),
        WM_DPICHANGED => {
            if !shared.is_some_and(|shared| shared.keep_rect.get()) {
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            push(hwnd, Event::Dpi);
            return Some(LRESULT(0));
        }
        WM_GETMINMAXINFO => {
            if let Some(shared) = shared {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let (min_width, min_height) = shared.min_pixels.get();
                info.ptMinTrackSize = POINT { x: min_width, y: min_height };
                return Some(LRESULT(0));
            }
        }
        WM_CLOSE => {
            push(hwnd, Event::Close);
            return Some(LRESULT(0));
        }
        WM_ENTERSIZEMOVE => {
            SetTimer(Some(hwnd), MODAL_TIMER, USER_TIMER_MINIMUM, None);
            push(hwnd, Event::SizeMove(true));
        }
        WM_EXITSIZEMOVE => {
            let _ = KillTimer(Some(hwnd), MODAL_TIMER);
            push(hwnd, Event::SizeMove(false));
        }
        WM_TIMER if wparam.0 == MODAL_TIMER => {
            if let Some(tick) = MODAL_TICK.with(|cell| cell.get()) {
                tick();
            }
            return Some(LRESULT(0));
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED if shared.is_none() => {
            push(hwnd, Event::App { message, wparam: wparam.0, lparam: lparam.0 });
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
            push(hwnd, Event::Paint);
            return Some(LRESULT(0));
        }
        app_message if app_message >= WM_APP => {
            push(hwnd, Event::App { message, wparam: wparam.0, lparam: lparam.0 });
            return Some(LRESULT(0));
        }
        _ => {}
    }
    None
}

fn hit_test(hwnd: HWND, shared: &Shared, screen_x: i32, screen_y: i32) -> u32 {
    const RESIZE_BORDER: f32 = 6.0;
    if shared.click_through.get() {
        return HTTRANSPARENT as u32;
    }
    let mut window_rect = RECT::default();
    unsafe {
        let _ = GetWindowRect(hwnd, &mut window_rect);
    }
    let (x, y) = (screen_x - window_rect.left, screen_y - window_rect.top);
    let (width, height) = (window_rect.right - window_rect.left, window_rect.bottom - window_rect.top);
    if shared.resizable.get() && !is_maximized(hwnd) {
        let border = (RESIZE_BORDER * unsafe { GetDpiForWindow(hwnd) } as f32 / BASE_DPI).round() as i32;
        let left = x < border;
        let right = x >= width - border;
        let top = y < border;
        let bottom = y >= height - border;
        let code = match (left, right, top, bottom) {
            (true, _, true, _) => HTTOPLEFT,
            (_, true, true, _) => HTTOPRIGHT,
            (true, _, _, true) => HTBOTTOMLEFT,
            (_, true, _, true) => HTBOTTOMRIGHT,
            (true, ..) => HTLEFT,
            (_, true, ..) => HTRIGHT,
            (_, _, true, _) => HTTOP,
            (.., true) => HTBOTTOM,
            _ => 0,
        };
        if code != 0 {
            return code;
        }
    }
    let client_point = point(x as f32, y as f32);
    for (region, hit) in shared.regions.borrow().iter().rev() {
        if region.contains(client_point) {
            return match hit {
                Hit::Client => HTCLIENT,
                Hit::Caption => HTCAPTION,
                Hit::Through => HTTRANSPARENT as u32,
            };
        }
    }
    HTCLIENT
}

/// the system cross stretches at 150%
fn cross_cursor(dpi: u32) -> Option<HCURSOR> {
    thread_local! {
        static CROSSES: RefCell<HashMap<u32, Option<HCURSOR>>> = RefCell::new(HashMap::new());
    }
    CROSSES.with(|crosses| *crosses.borrow_mut().entry(dpi).or_insert_with(|| draw_cross(dpi)))
}

fn draw_cross(dpi: u32) -> Option<HCURSOR> {
    let (size, pixels) = cross_pixels(dpi)?;
    let mid = (size / 2) as u32;
    let icon = unsafe { icon_from_pixels(size, &pixels, Some((mid, mid))) }?;
    Some(HCURSOR(icon.0))
}

pub fn cross_pixels(dpi: u32) -> Option<(i32, Vec<u8>)> {
    const ARM: f32 = 11.0;
    const DARK_ALPHA: f32 = 0.6;
    const WHITE_ALPHA: f32 = 0.95;
    let size = unsafe { GetSystemMetricsForDpi(SM_CXCURSOR, dpi) };
    let mid = (size / 2) as f32;
    let arm = (ARM * dpi as f32 / BASE_DPI).round();
    let graphics = graphics();
    let texture = Texture::new(&graphics, size as u32, size as u32, false, true).ok()?;
    let mut painter = Painter::new(&graphics, texture.target(&graphics).ok()?, 1.0);
    painter.clear(Color::TRANSPARENT);
    let (arm_start, arm_end) = (mid - arm, mid + arm + 1.0);
    let dark = Color::BLACK.alpha(DARK_ALPHA);
    painter.fill(rect(arm_start - 1.0, mid - 1.0, arm_end + 1.0, mid + 2.0), dark);
    painter.fill(rect(mid - 1.0, arm_start - 1.0, mid + 2.0, mid - 1.0), dark);
    painter.fill(rect(mid - 1.0, mid + 2.0, mid + 2.0, arm_end + 1.0), dark);
    let white = Color::WHITE.alpha(WHITE_ALPHA);
    painter.fill(rect(arm_start, mid, arm_end, mid + 1.0), white);
    painter.fill(rect(mid, arm_start, mid + 1.0, mid), white);
    painter.fill(rect(mid, mid + 1.0, mid + 1.0, arm_end), white);
    painter.finish();
    Some((size, texture.read(&graphics).ok()?))
}

pub unsafe fn icon_from_pixels(size: i32, pixels: &[u8], hotspot: Option<(u32, u32)>) -> Option<HICON> {
    let mut bits = std::ptr::null_mut();
    let color = CreateDIBSection(None, &bitmap_info(size, size), DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    let out = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * BYTES_PER_PIXEL as i32) as usize);
    // icons keep straight alpha
    for (pixel, source) in
        out.as_chunks_mut::<BYTES_PER_PIXEL>().0.iter_mut().zip(pixels.as_chunks::<BYTES_PER_PIXEL>().0)
    {
        let alpha = source[3] as u32;
        if alpha == 0 {
            pixel.fill(0);
            continue;
        }
        for channel in 0..3 {
            pixel[channel] = ((source[channel] as u32 * 255 + alpha / 2) / alpha).min(255) as u8;
        }
        pixel[3] = source[3];
    }
    let mask = CreateBitmap(size, size, 1, 1, None);
    let (x, y) = hotspot.unwrap_or((0, 0));
    let info = ICONINFO { fIcon: hotspot.is_none().into(), xHotspot: x, yHotspot: y, hbmMask: mask, hbmColor: color };
    let icon = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(color.into());
    let _ = DeleteObject(mask.into());
    icon
}

fn set_cursor(hwnd: HWND, cursor: Cursor) {
    if cursor == Cursor::Cross {
        if let Some(cross) = cross_cursor(unsafe { GetDpiForWindow(hwnd) }) {
            unsafe { SetCursor(Some(cross)) };
            return;
        }
    }
    let id = match cursor {
        Cursor::Arrow => IDC_ARROW,
        Cursor::Hand => IDC_HAND,
        Cursor::IBeam => IDC_IBEAM,
        Cursor::Cross => IDC_CROSS,
        Cursor::Move => IDC_SIZEALL,
        Cursor::ResizeHorizontal => IDC_SIZEWE,
        Cursor::ResizeVertical => IDC_SIZENS,
        Cursor::ResizeDiagonalDown => IDC_SIZENWSE,
        Cursor::ResizeDiagonalUp => IDC_SIZENESW,
    };
    unsafe {
        if let Ok(cursor) = LoadCursorW(None, id) {
            SetCursor(Some(cursor));
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Frame,
    Card,
    Tool,
    Cover,
}

pub struct WindowOptions {
    pub title: String,
    pub style: Style,
    pub rect: RECT,
    pub topmost: bool,
    pub min_dips: (f32, f32),
    pub exclude_from_capture: bool,
}

pub struct Backdrop {
    pub texture: Texture,
    pub origin: (i32, i32),
    pub at: Instant,
    pub size: (i32, i32),
}

pub struct Window {
    pub hwnd: HWND,
    pub shared: Rc<Shared>,
    surface: Option<Surface>,
    pub scale: f32,
    pub width: u32,
    pub height: u32,
    pub input: Input,
    pub ui: UiState,
    pub dirty: bool,
    last_frame: Option<Instant>,
    pub visible: bool,
    pub backdrop: Option<Backdrop>,
    pub frozen_backdrop: bool,
    last_click: (Option<Instant>, i32, i32, u32),
    pub moving: bool,
}

impl Window {
    pub fn new(options: WindowOptions) -> Result<Window> {
        let (style, mut extended_style) = match options.style {
            Style::Frame => (WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE(0)),
            Style::Card => (WS_POPUP, WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE),
            Style::Tool => (WS_POPUP, WS_EX_TOOLWINDOW),
            Style::Cover => (WS_POPUP, WS_EX_TOOLWINDOW),
        };
        extended_style |= WS_EX_NOREDIRECTIONBITMAP;
        if options.topmost {
            extended_style |= WS_EX_TOPMOST;
        }
        let rect = options.rect;
        let title = wide(&options.title);
        let hwnd = unsafe {
            CreateWindowExW(
                extended_style,
                CLASS,
                PCWSTR(title.as_ptr()),
                style,
                rect.left,
                rect.top,
                (rect.right - rect.left).max(1),
                (rect.bottom - rect.top).max(1),
                None,
                None,
                GetModuleHandleW(None).ok().map(|module| module.into()),
                None,
            )?
        };
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / BASE_DPI;
        let shared = Rc::new(Shared {
            regions: RefCell::new(Vec::new()),
            resizable: Cell::new(options.style == Style::Frame),
            cursor: Cell::new(Cursor::Arrow),
            min_pixels: Cell::new(((options.min_dips.0 * scale) as i32, (options.min_dips.1 * scale) as i32)),
            keep_rect: Cell::new(options.style == Style::Cover),
            no_activate: Cell::new(options.style == Style::Card),
            click_through: Cell::new(false),
            high_surrogate: Cell::new(0),
            tracking: Cell::new(false),
        });
        SHARED.with(|table| table.borrow_mut().insert(hwnd.0 as isize, shared.clone()));
        unsafe {
            // cards draw their own corners and shadow
            let corner = if options.style == Style::Frame { DWMWCP_ROUND } else { DWMWCP_DONOTROUND };
            set_dwm(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, corner.0 as u32);
            set_dwm(hwnd, DWMWA_BORDER_COLOR, 0xFFFF_FFFE);
            set_dwm(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
            if options.style != Style::Frame {
                set_dwm(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, 1);
            }
            if options.style != Style::Frame {
                set_dwm(hwnd, DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED.0 as u32);
            }
            if options.exclude_from_capture {
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            // makes windows ask WM_NCCALCSIZE again
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let mut window = Window {
            hwnd,
            shared,
            surface: None,
            scale,
            width: 0,
            height: 0,
            input: Input::default(),
            ui: UiState::default(),
            dirty: true,
            last_frame: None,
            visible: false,
            backdrop: None,
            frozen_backdrop: false,
            last_click: (None, 0, 0, 0),
            moving: false,
        };
        window.update_size();
        Ok(window)
    }

    fn update_size(&mut self) {
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        self.width = (client.right - client.left).max(1) as u32;
        self.height = (client.bottom - client.top).max(1) as u32;
    }

    pub fn size_dips(&self) -> Point {
        point(self.width as f32 / self.scale, self.height as f32 / self.scale)
    }

    pub fn screen_rect(&self) -> RECT {
        let mut rect = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rect);
        }
        rect
    }

    pub fn handle(&mut self, event: &Event) {
        const DOUBLE_CLICK_DISTANCE: i32 = 4;
        let scale = self.scale;
        match *event {
            Event::MouseMove(x, y) => {
                self.input.mouse = point(x as f32 / scale, y as f32 / scale);
                self.input.inside = true;
            }
            Event::MouseLeave => {
                if !self.input.down.iter().any(|candidate| *candidate) {
                    self.input.inside = false;
                }
            }
            Event::Button { button, down, x, y } => {
                self.input.mouse = point(x as f32 / scale, y as f32 / scale);
                self.input.inside = true;
                self.input.down[button] = down;
                if down {
                    self.input.pressed[button] = true;
                    self.input.press_position = self.input.mouse;
                    if button == 0 {
                        let now = Instant::now();
                        let limit = Duration::from_millis(unsafe { GetDoubleClickTime() } as u64);
                        let (last, last_x, last_y, clicks) = self.last_click;
                        let near =
                            (x - last_x).abs() <= DOUBLE_CLICK_DISTANCE && (y - last_y).abs() <= DOUBLE_CLICK_DISTANCE;
                        let count = if last.is_some_and(|clicked_at| now.duration_since(clicked_at) <= limit) && near {
                            clicks + 1
                        } else {
                            1
                        };
                        self.last_click = (Some(now), x, y, count);
                        self.input.clicks = count;
                    }
                } else {
                    self.input.released[button] = true;
                }
            }
            Event::Wheel { delta, horizontal } => {
                if horizontal {
                    self.input.wheel_x += delta;
                } else {
                    self.input.wheel += delta;
                }
            }
            Event::Key { virtual_key, down } => {
                self.input.modifiers = current_modifiers();
                if down {
                    self.input.keys.push(Key { virtual_key, modifiers: self.input.modifiers });
                }
            }
            Event::Char(character) => self.input.chars.push(character),
            Event::Focus(focused) => {
                self.input.focused = focused;
                if !focused {
                    self.input.down = [false; MOUSE_BUTTON_COUNT];
                }
            }
            Event::Resized => self.update_size(),
            Event::Dpi => {
                self.scale = unsafe { GetDpiForWindow(self.hwnd) } as f32 / BASE_DPI;
                self.update_size();
            }
            Event::SizeMove(on) => self.moving = on,
            _ => {}
        }
        self.dirty = true;
    }

    pub fn needs_frame(&self, now: Instant) -> bool {
        self.visible && (self.dirty || self.ui.wake_at.is_some_and(|wake| wake <= now))
    }

    pub fn next_wake(&self) -> Option<Instant> {
        if self.visible {
            self.ui.wake_at
        } else {
            None
        }
    }

    pub fn frame(&mut self, theme: &Theme, draw: impl FnOnce(&mut Ui)) {
        let graphics = graphics();
        let window_rect = self.screen_rect();
        if self.surface.is_none() {
            match Surface::new(&graphics, self.hwnd, self.width, self.height) {
                Ok(surface) => self.surface = Some(surface),
                Err(error) => {
                    crate::system::log(&format!("window surface failed: {error}"));
                    return;
                }
            }
        }
        let surface = self.surface.as_mut().unwrap();
        if let Err(error) = surface.resize(self.width, self.height) {
            crate::system::log(&format!("resize failed: {error}"));
            crate::app::device_lost();
            return;
        }
        let target = match surface.target(&graphics) {
            Ok(target) => target,
            Err(error) => {
                crate::system::log(&format!("no back buffer: {error}"));
                crate::app::device_lost();
                return;
            }
        };
        let now = Instant::now();
        // an idle wait isnt motion
        let elapsed = match self.last_frame {
            Some(last) if self.ui.animating => now.duration_since(last).as_secs_f32(),
            _ => refresh_period(),
        };
        self.last_frame = Some(now);
        let backdrop = self.backdrop.as_ref().map(|backdrop| {
            (
                backdrop,
                point((window_rect.left - backdrop.origin.0) as f32, (window_rect.top - backdrop.origin.1) as f32),
            )
        });
        #[cfg(feature = "preview")]
        let target_view = target.target_view.clone();
        render(&graphics, target, self.scale, &mut self.ui, &self.input, theme, elapsed, backdrop, draw);
        #[cfg(feature = "preview")]
        if headless() {
            keep_snap(self.hwnd, &graphics, &target_view, self.width, self.height);
        }
        let result = surface.present();
        if result.is_err() {
            crate::system::log(&format!("present failed: {result:?}"));
            crate::app::device_lost();
        }
        let scale = self.scale;
        *self.shared.regions.borrow_mut() =
            self.ui.regions.iter().map(|(region, hit)| (region.scale(scale), *hit)).collect();
        self.shared.cursor.set(self.ui.cursor);
        self.input.end_frame();
        self.dirty = self.ui.animating;
    }

    /// stops the old picture flashing on show
    pub fn clear(&mut self) {
        if let Some(surface) = self.surface.as_mut() {
            let graphics = graphics();
            if let Ok(target) = surface.target(&graphics) {
                let mut painter = Painter::new(&graphics, target, self.scale);
                painter.clear(Color::TRANSPARENT);
                painter.finish();
                let _ = surface.present();
            }
        }
    }

    pub fn show(&mut self, activate: bool) {
        if !headless() {
            self.show_now(activate);
        }
        self.visible = true;
        self.dirty = true;
    }

    fn show_now(&self, activate: bool) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if activate { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if activate {
                force_foreground(self.hwnd);
            }
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        self.visible = false;
        self.input = Input::default();
    }

    pub fn set_rect(&mut self, rect: RECT) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                None,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        self.update_size();
        self.dirty = true;
    }

    pub fn move_to(&mut self, x: i32, y: i32) {
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    pub fn raise(&self, topmost: bool) {
        unsafe {
            let after = if topmost { HWND_TOPMOST } else { HWND_TOP };
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    pub fn minimize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
        }
    }

    pub fn toggle_maximize(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, if is_maximized(self.hwnd) { SW_RESTORE } else { SW_MAXIMIZE });
        }
    }

    pub fn maximized(&self) -> bool {
        is_maximized(self.hwnd)
    }

    /// needs the window excluded from capture
    pub fn refresh_backdrop(&mut self, force: bool, every: Duration) {
        if self.frozen_backdrop && self.backdrop.is_some() && !force {
            return;
        }
        let screen = self.screen_rect();
        let (width, height) = (screen.right - screen.left, screen.bottom - screen.top);
        if let Some(backdrop) = &self.backdrop {
            let inside = screen.left - backdrop.origin.0 >= BACKDROP_MARGIN / 2
                && screen.top - backdrop.origin.1 >= BACKDROP_MARGIN / 2
                && screen.right <= backdrop.origin.0 + backdrop.size.0 - BACKDROP_MARGIN / 2
                && screen.bottom <= backdrop.origin.1 + backdrop.size.1 - BACKDROP_MARGIN / 2;
            if !force && inside && backdrop.at.elapsed() < every {
                return;
            }
        }
        let grab = RECT {
            left: screen.left - BACKDROP_MARGIN,
            top: screen.top - BACKDROP_MARGIN,
            right: screen.left + width + BACKDROP_MARGIN,
            bottom: screen.top + height + BACKDROP_MARGIN,
        };
        let Some(image) = crate::capture::grab_rect(&grab) else { return };
        let graphics = graphics();
        let reuse = self
            .backdrop
            .as_ref()
            .is_some_and(|backdrop| backdrop.texture.width == image.width && backdrop.texture.height == image.height);
        if reuse {
            let backdrop = self.backdrop.as_mut().unwrap();
            backdrop.texture.upload(&graphics, &image.pixels, image.width * BYTES_PER_PIXEL as u32);
            backdrop.texture.build_pyramid(&graphics);
            backdrop.origin = (grab.left, grab.top);
            backdrop.at = Instant::now();
        } else if let Ok(texture) = Texture::from_pixels(
            &graphics,
            image.width,
            image.height,
            &image.pixels,
            image.width * BYTES_PER_PIXEL as u32,
            true,
        ) {
            self.backdrop = Some(Backdrop {
                texture,
                origin: (grab.left, grab.top),
                at: Instant::now(),
                size: (image.width as i32, image.height as i32),
            });
        }
        self.dirty = true;
    }

    pub fn backdrop_due(&self, every: Duration) -> Option<Instant> {
        if !self.visible || self.frozen_backdrop {
            return None;
        }
        Some(self.backdrop.as_ref().map_or_else(Instant::now, |backdrop| backdrop.at + every))
    }

    pub fn destroy(&mut self) {
        SHARED.with(|table| table.borrow_mut().remove(&(self.hwnd.0 as isize)));
        self.surface = None;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render(
    graphics: &Graphics,
    target: Target,
    scale: f32,
    ui_state: &mut UiState,
    input: &Input,
    theme: &Theme,
    elapsed: f32,
    backdrop: Option<(&Backdrop, Point)>,
    draw: impl FnOnce(&mut Ui),
) {
    let mut painter = Painter::new(graphics, target, scale);
    painter.clear(Color::TRANSPARENT);
    if let Some((backdrop, offset)) = backdrop {
        painter.set_backdrop(&backdrop.texture, offset);
    }
    let mut ui = Ui::new(painter, ui_state, input, theme, elapsed);
    draw(&mut ui);
    ui.finish().finish();
}

pub fn refresh_period() -> f32 {
    const FALLBACK_RATE: f32 = 60.0;
    thread_local! {
        static PERIOD: f32 = unsafe {
            let mut info =
                DWM_TIMING_INFO { cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32, ..Default::default() };
            let rate = match DwmGetCompositionTimingInfo(HWND::default(), &mut info) {
                Ok(()) => info.rateRefresh,
                Err(_) => UNSIGNED_RATIO::default(),
            };
            if rate.uiNumerator > 0 && rate.uiDenominator > 0 {
                rate.uiDenominator as f32 / rate.uiNumerator as f32
            } else {
                1.0 / FALLBACK_RATE
            }
        };
    }
    PERIOD.with(|period| *period)
}

unsafe fn set_dwm(hwnd: HWND, attribute: DWMWINDOWATTRIBUTE, value: u32) {
    let _ = DwmSetWindowAttribute(hwnd, attribute, &value as *const u32 as *const _, size_of::<u32>() as u32);
}

pub fn current_modifiers() -> Modifiers {
    let held = |key: VIRTUAL_KEY| unsafe { GetKeyState(key.0 as i32) } < 0;
    Modifiers { ctrl: held(VK_CONTROL), shift: held(VK_SHIFT), alt: held(VK_MENU), win: held(VK_LWIN) || held(VK_RWIN) }
}

/// a fake key press makes us the active app
pub fn force_foreground(hwnd: HWND) {
    unsafe {
        if GetForegroundWindow() == hwnd {
            return;
        }
        crate::hook::tap_mask_key();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
}
