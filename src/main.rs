#![windows_subsystem = "windows"]

mod app;
mod border;
mod capture;
mod clipboard;
mod editor;
mod export;
mod frame;
mod gallery;
mod geometry;
mod graphics;
mod history;
mod hook;
mod image;
mod ocr;
mod overlay;
mod pin;
mod settings;
mod settings_ui;
mod system;
mod toast;
mod tray;
mod ui;
mod window;
mod worker;

use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2};

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    std::panic::set_hook(Box::new(|info| system::log(&format!("panic: {info}"))));
    #[cfg(feature = "preview")]
    if let Some(at) = arguments.iter().position(|argument| argument == "--preview") {
        let folder =
            arguments.get(at + 1).map_or_else(|| std::path::PathBuf::from("preview"), std::path::PathBuf::from);
        exit(app::preview::run(&folder));
    }
    exit(app::run(&arguments));
}

// gpu first, or the exit code is 0x87a
fn exit(code: i32) -> ! {
    ui::color_picker::release();
    graphics::release();
    std::process::exit(code)
}
