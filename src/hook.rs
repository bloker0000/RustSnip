// sees shortcuts before explorer does
// only posts, windows drops slow hooks
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::RwLock;

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings::{is_modifier, Hotkey, Settings};

pub const WM_HOTKEY_ACTION: u32 = WM_APP + 1;
pub const WM_OVERLAY_KEY: u32 = WM_APP + 2;
pub const WM_RECORDED: u32 = WM_APP + 3;
pub const OVERLAY_CTRL: isize = 1;
pub const OVERLAY_SHIFT: isize = 2;
pub const OVERLAY_ALT: isize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Snip,
    FullScreen,
    Window,
    Repeat,
    Text,
    Color,
    History,
    PinClipboard,
}

impl Action {
    pub const ALL: [Action; 8] = [
        Action::Snip,
        Action::FullScreen,
        Action::Window,
        Action::Repeat,
        Action::Text,
        Action::Color,
        Action::History,
        Action::PinClipboard,
    ];
    pub fn index(self) -> usize {
        Action::ALL.iter().position(|action| *action == self).unwrap_or(0)
    }
}

static BINDINGS: RwLock<Vec<(Hotkey, Action)>> = RwLock::new(Vec::new());
static PRINT_SCREEN: AtomicBool = AtomicBool::new(true);
static PAUSED: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
static TARGET: AtomicIsize = AtomicIsize::new(0);
/// overlay keys even without focus
static OVERLAY: AtomicIsize = AtomicIsize::new(0);
static SWALLOWED: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

const OWN_INPUT: usize = 0x5253_4E50;
/// unassigned, keeps start closed
const MASK_KEY: VIRTUAL_KEY = VIRTUAL_KEY(0xE8);
/// key in the low 16 bits, modifiers above
const VIRTUAL_KEY_BITS: usize = 0xFFFF;
const CTRL_BIT: u32 = 16;
const ALT_BIT: u32 = 17;
const SHIFT_BIT: u32 = 18;
const WIN_BIT: u32 = 19;

pub fn configure(settings: &Settings) {
    let list = vec![
        (settings.key_snip, Action::Snip),
        (settings.key_full_screen, Action::FullScreen),
        (settings.key_window, Action::Window),
        (settings.key_repeat, Action::Repeat),
        (settings.key_text, Action::Text),
        (settings.key_color, Action::Color),
        (settings.key_history, Action::History),
        (settings.key_pin_clipboard, Action::PinClipboard),
    ];
    *BINDINGS.write().unwrap() = list.into_iter().filter(|(hotkey, _)| hotkey.is_set()).collect();
    PRINT_SCREEN.store(settings.print_screen, Ordering::Relaxed);
}

pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
}

pub fn paused() -> bool {
    PAUSED.load(Ordering::Relaxed)
}

pub fn set_recording(on: bool) {
    RECORDING.store(on, Ordering::Relaxed);
}

pub fn set_overlay(hwnd: Option<HWND>) {
    OVERLAY.store(hwnd.map_or(0, |handle| handle.0 as isize), Ordering::Relaxed);
}

pub fn start(target: HWND) {
    TARGET.store(target.0 as isize, Ordering::Relaxed);
    std::thread::spawn(|| unsafe {
        let module = GetModuleHandleW(None).ok();
        if SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_key), module.map(|module| module.into()), 0).is_err() {
            crate::system::log("keyboard hook failed, shortcuts stay with windows");
            return;
        }
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {}
    });
}

fn post(message: u32, wparam: usize, lparam: isize) {
    let target = HWND(TARGET.load(Ordering::Relaxed) as *mut _);
    unsafe {
        let _ = PostMessageW(Some(target), message, WPARAM(wparam), LPARAM(lparam));
    }
}

unsafe extern "system" fn on_key(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
        if key.dwExtraInfo != OWN_INPUT && swallow(key.vkCode as u16, wparam.0 as u32) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wparam, lparam)
}

fn held(key: VIRTUAL_KEY) -> bool {
    unsafe { GetAsyncKeyState(key.0 as i32) as u16 & 0x8000 != 0 }
}

fn modifiers_now() -> (bool, bool, bool, bool) {
    (held(VK_CONTROL), held(VK_MENU), held(VK_SHIFT), held(VK_LWIN) || held(VK_RWIN))
}

fn swallow(virtual_key: u16, message: u32) -> bool {
    let pressed = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    let slot = &SWALLOWED[(virtual_key & 0xFF) as usize];
    if !pressed {
        // eat the release too
        return slot.swap(false, Ordering::Relaxed);
    }
    if slot.load(Ordering::Relaxed) {
        return true;
    }
    if is_modifier(virtual_key) {
        return false;
    }
    let (ctrl, alt, shift, win) = modifiers_now();

    if RECORDING.load(Ordering::Relaxed) {
        let packed = virtual_key as usize
            | (ctrl as usize) << CTRL_BIT
            | (alt as usize) << ALT_BIT
            | (shift as usize) << SHIFT_BIT
            | (win as usize) << WIN_BIT;
        slot.store(true, Ordering::Relaxed);
        if win {
            mask_start_menu();
        }
        post(WM_RECORDED, packed, 0);
        return true;
    }

    let overlay = OVERLAY.load(Ordering::Relaxed);
    if overlay != 0 {
        let foreground = unsafe { GetForegroundWindow() };
        if foreground.0 as isize != overlay {
            let modifiers =
                (ctrl as isize * OVERLAY_CTRL) | (shift as isize * OVERLAY_SHIFT) | (alt as isize * OVERLAY_ALT);
            post(WM_OVERLAY_KEY, virtual_key as usize, modifiers);
            slot.store(true, Ordering::Relaxed);
            return true;
        }
    }

    if PAUSED.load(Ordering::Relaxed) {
        return false;
    }

    let mut action = None;
    if virtual_key == VK_SNAPSHOT.0 && PRINT_SCREEN.load(Ordering::Relaxed) && !ctrl && !alt && !shift && !win {
        action = Some(Action::Snip);
    }
    if action.is_none() {
        let bindings = BINDINGS.read().unwrap();
        action = bindings
            .iter()
            .find(|(hotkey, _)| {
                hotkey.virtual_key == virtual_key
                    && hotkey.ctrl == ctrl
                    && hotkey.alt == alt
                    && hotkey.shift == shift
                    && hotkey.win == win
            })
            .map(|(_, action)| *action);
    }
    let Some(action) = action else { return false };
    slot.store(true, Ordering::Relaxed);
    if win || alt {
        mask_start_menu();
    }
    post(WM_HOTKEY_ACTION, action.index(), 0);
    true
}

pub fn unpack(packed: usize) -> Hotkey {
    Hotkey {
        virtual_key: (packed & VIRTUAL_KEY_BITS) as u16,
        ctrl: packed & (1 << CTRL_BIT) != 0,
        alt: packed & (1 << ALT_BIT) != 0,
        shift: packed & (1 << SHIFT_BIT) != 0,
        win: packed & (1 << WIN_BIT) != 0,
    }
}

fn send_mask(flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: MASK_KEY, wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: OWN_INPUT },
        },
    }
}

fn mask_start_menu() {
    let inputs = [send_mask(KEYBD_EVENT_FLAGS(0)), send_mask(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

pub fn tap_mask_key() {
    mask_start_menu();
}
