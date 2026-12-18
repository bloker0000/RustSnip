use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Foundation::{HWND, POINT, RECT};

use super::*;
use crate::image::{encode_png, Image};
use crate::settings::PngLevel;
use crate::window::Event;

struct Blob {
    x: f32,
    y: f32,
    radius: f32,
    color: [f32; 3],
}

const BLOBS: [Blob; 6] = [
    Blob { x: -1900.0, y: 500.0, radius: 1100.0, color: [1.0, 0.45, 0.2] },
    Blob { x: 700.0, y: 250.0, radius: 1200.0, color: [0.25, 0.5, 1.0] },
    Blob { x: 2900.0, y: 1600.0, radius: 1300.0, color: [0.1, 0.8, 0.65] },
    Blob { x: 2000.0, y: 300.0, radius: 800.0, color: [0.9, 0.3, 0.8] },
    Blob { x: 300.0, y: 1900.0, radius: 1000.0, color: [1.0, 0.82, 0.25] },
    Blob { x: -600.0, y: 1300.0, radius: 900.0, color: [0.4, 0.3, 0.95] },
];

const WINDOWS: [(f32, f32, f32, f32, bool); 3] = [
    (160.0, 140.0, 1700.0, 1180.0, false),
    (1950.0, 640.0, 3500.0, 1900.0, true),
    (-2300.0, 200.0, -900.0, 1100.0, false),
];

fn color_at(x: f32, y: f32) -> [f32; 3] {
    let mut color = [0.07, 0.08, 0.14];
    for blob in &BLOBS {
        let distance = ((x - blob.x).powi(2) + (y - blob.y).powi(2)).sqrt() / blob.radius;
        let weight = (-distance * distance * 2.2).exp() * 0.85;
        for i in 0..3 {
            color[i] = color[i] * (1.0 - weight) + blob.color[i] * weight;
        }
    }
    for (x0, y0, x1, y1, dark) in WINDOWS {
        if x >= x0 && x < x1 && y >= y0 && y < y1 {
            let base = if dark { [0.12, 0.12, 0.14] } else { [0.96, 0.96, 0.97] };
            let (local_x, local_y) = (x - x0, y - y0);
            if local_y < 48.0 {
                return if dark { [0.17, 0.17, 0.2] } else { [0.9, 0.9, 0.92] };
            }
            let line = ((local_y - 80.0) / 34.0).floor();
            let in_line = (local_y - 80.0).rem_euclid(34.0) < 12.0 && local_y > 80.0;
            let len = 300.0 + ((line * 7919.0).sin().abs() * 900.0);
            if in_line && local_x > 60.0 && local_x < 60.0 + len.min(x1 - x0 - 120.0) {
                return if dark {
                    match (line as i32).rem_euclid(4) {
                        0 => [0.55, 0.75, 1.0],
                        1 => [0.95, 0.6, 0.4],
                        2 => [0.6, 0.9, 0.6],
                        _ => [0.8, 0.8, 0.85],
                    }
                } else {
                    [0.25, 0.27, 0.32]
                };
            }
            return base;
        }
    }
    color
}

pub fn desktop(area: &RECT) -> Image {
    let (width, height) = ((area.right - area.left).max(1) as u32, (area.bottom - area.top).max(1) as u32);
    let mut image = Image::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let color = color_at((area.left + x as i32) as f32, (area.top + y as i32) as f32);
            let index = ((y * width + x) * 4) as usize;
            image.pixels[index] = (color[2] * 255.0) as u8;
            image.pixels[index + 1] = (color[1] * 255.0) as u8;
            image.pixels[index + 2] = (color[0] * 255.0) as u8;
            image.pixels[index + 3] = 255;
        }
    }
    image
}

fn pump(app: &mut App, frames: u32) {
    for _ in 0..frames {
        unsafe {
            let mut message = MSG::default();
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        app.tick();
        std::thread::sleep(Duration::from_millis(16));
    }
}

fn save(folder: &Path, name: &str, window: &Window, half: bool) {
    let Some(out) = compose(name, window) else { return };
    write(folder, name, &if half { out.resize(out.width / 2, out.height / 2) } else { out });
}

fn compose(name: &str, window: &Window) -> Option<Image> {
    let Some(image) = window::snap(window.hwnd) else {
        log(&format!("preview: no frame for {name}"));
        return None;
    };
    let bounds = window.screen_rect();
    let mut out = desktop(&RECT {
        left: bounds.left,
        top: bounds.top,
        right: bounds.left + image.width as i32,
        bottom: bounds.top + image.height as i32,
    });
    over(&mut out.pixels, &image.pixels);
    Some(out)
}

fn over(destination: &mut [u8], source: &[u8]) {
    for (base, top) in destination.as_chunks_mut::<4>().0.iter_mut().zip(source.as_chunks::<4>().0) {
        let alpha = top[3] as u32;
        for channel in 0..3 {
            base[channel] = (top[channel] as u32 + base[channel] as u32 * (255 - alpha) / 255).min(255) as u8;
        }
    }
}

fn with_cursor(image: &Image, at: (i32, i32), dpi: u32) -> Option<Image> {
    let (size, pixels) = window::cross_pixels(dpi)?;
    let mid = size / 2;
    let (x0, y0) = (at.0 - mid, at.1 - mid);
    let mut out = image.crop(x0, y0, size as u32, size as u32);
    over(&mut out.pixels, &pixels);
    Some(out)
}

fn write(folder: &Path, name: &str, out: &Image) {
    match encode_png(out, PngLevel::Fast) {
        Ok(png) => {
            let _ = std::fs::write(folder.join(format!("{name}.png")), png);
        }
        Err(error) => log(&format!("preview: {name}: {error}")),
    }
}

fn press(app: &mut App, hwnd: HWND, x: i32, y: i32, down: bool) {
    app.route(hwnd, Event::Button { button: 0, down, x, y });
}

fn drag(app: &mut App, hwnd: HWND, from: (i32, i32), to: (i32, i32), release: bool) {
    app.route(hwnd, Event::MouseMove(from.0, from.1));
    pump(app, 2);
    press(app, hwnd, from.0, from.1, true);
    pump(app, 1);
    for i in 1..=8 {
        let progress = i as f32 / 8.0;
        let x = from.0 + ((to.0 - from.0) as f32 * progress) as i32;
        let y = from.1 + ((to.1 - from.1) as f32 * progress) as i32;
        app.route(hwnd, Event::MouseMove(x, y));
        pump(app, 1);
    }
    if release {
        press(app, hwnd, to.0, to.1, false);
        pump(app, 1);
    }
}

fn key(app: &mut App, hwnd: HWND, virtual_key: u8) {
    app.route(hwnd, Event::Key { virtual_key: virtual_key as u16, down: true });
    app.route(hwnd, Event::Key { virtual_key: virtual_key as u16, down: false });
    pump(app, 2);
}

/// a star with see-through points, standing in for a logo
fn star() -> Image {
    const SIDE: u32 = 128;
    const POINTS: usize = 5;
    const INNER: f32 = 0.42;
    let mut image = Image::new(SIDE, SIDE);
    for pixel in image.pixels.as_chunks_mut::<4>().0 {
        *pixel = [0x00, 0x8C, 0xFF, 0xFF];
    }
    let center = SIDE as f32 * 0.5;
    let corners: Vec<crate::geometry::Point> = (0..POINTS * 2)
        .map(|i| {
            let angle = i as f32 * std::f32::consts::PI / POINTS as f32 - std::f32::consts::FRAC_PI_2;
            let reach = if i % 2 == 0 { center } else { center * INNER };
            crate::geometry::point(center + reach * angle.cos(), center + reach * angle.sin())
        })
        .collect();
    image.mask_polygon(&corners);
    image
}

type Look = Box<dyn Fn(&mut crate::settings::Settings)>;

/// the border page in a few looks, each with the full size result
fn border_shots(app: &mut App, folder: &Path, prefix: &str) {
    use crate::settings::{BorderStyle, PatternShape};
    let before = app.context.settings.clone();
    let data = crate::system::app_folder();
    let logo = data.join("logo.png").display().to_string();
    let picture = data.join("picture.png").display().to_string();
    let _ = std::fs::write(&logo, encode_png(&star(), PngLevel::Fast).unwrap_or_default());
    let wallpaper = desktop(&RECT { left: -2400, top: 0, right: 600, bottom: 1800 });
    let _ = std::fs::write(&picture, encode_png(&wallpaper, PngLevel::Fast).unwrap_or_default());
    let looks: Vec<(&str, Look)> = vec![
        (
            "solid",
            Box::new(|settings| {
                settings.border_width = 3;
                settings.border_radius = 10;
            }),
        ),
        (
            "gradient",
            Box::new(|settings| {
                settings.border_style = BorderStyle::Gradient;
                settings.border_width = 56;
                settings.border_color = "#FF8C00".into();
                settings.border_second_color = "#5E5CE6".into();
                settings.border_radius = 14;
                settings.border_shadow = 0.6;
            }),
        ),
        (
            "dots",
            Box::new(|settings| {
                settings.border_style = BorderStyle::Pattern;
                settings.border_width = 40;
                settings.border_color = "#101418".into();
                settings.border_second_color = "#34C759".into();
                settings.border_pattern_size = 8;
                settings.border_pattern_gap = 10;
                settings.border_pattern_tilt = 20.0;
                settings.border_shadow = 0.8;
            }),
        ),
        (
            "logo",
            Box::new(move |settings| {
                settings.border_style = BorderStyle::Pattern;
                settings.border_pattern = PatternShape::Image;
                settings.border_image = logo.clone();
                settings.border_width = 72;
                settings.border_color = "#1B1F2A".into();
                settings.border_pattern_size = 28;
                settings.border_pattern_gap = 18;
                settings.border_pattern_tilt = -15.0;
                settings.border_pattern_opacity = 0.85;
                settings.border_radius = 20;
                settings.border_shadow = 0.7;
            }),
        ),
        (
            "picture",
            Box::new(move |settings| {
                settings.border_style = BorderStyle::Picture;
                settings.border_image = picture.clone();
                settings.border_width = 64;
                settings.border_radius = 16;
                settings.border_shadow = 0.7;
            }),
        ),
    ];
    let snip = desktop(&RECT { left: 2000, top: 600, right: 2900, bottom: 1150 });
    for (name, look) in looks {
        app.context.settings = before.clone();
        app.context.settings.border = true;
        look(&mut app.context.settings);
        write(folder, &format!("{prefix}-{name}-snip"), &crate::border::apply(&snip, &app.context.settings));
        if let Some(settings_window) = app.settings.as_mut() {
            settings_window.page = settings_ui::page::BORDER;
            settings_window.window.dirty = true;
        }
        pump(app, 12);
        if let Some(settings_window) = app.settings.as_ref() {
            save(folder, &format!("{prefix}-{name}"), &settings_window.window, false);
        }
    }
    app.context.settings = before;
}

fn sample(area: RECT) -> Arc<Image> {
    Arc::new(desktop(&area))
}

pub fn run(folder: &Path) -> i32 {
    let _ = std::fs::remove_dir_all(folder);
    let _ = std::fs::create_dir_all(folder);
    let data = std::path::absolute(folder.join("data")).unwrap_or_else(|_| folder.join("data"));
    std::env::set_var("RUSTSNIP_DATA", &data);
    window::set_headless(true);
    START.get_or_init(Instant::now);
    if let Err(error) = crate::graphics::initialize() {
        log(&format!("preview: graphics failed: {error}"));
        return 1;
    }
    window::register_class();
    let Ok(main) = window::message_window("RustSnip.Preview") else { return 1 };
    let mut app = App::new(main);
    let started = Instant::now();

    let mut frozen = capture::freeze(false).expect("freeze");
    frozen.cursor = POINT { x: 1900, y: 1000 };
    let primary = frozen.monitors.iter().position(|monitor| monitor.primary).unwrap_or(0);
    app.overlay.open(&mut app.context, frozen, SnipMode::Rectangle, Purpose::Snip);
    pump(&mut app, 12);
    let screen = app.overlay.screens.iter().position(|candidate| {
        let bounds = candidate.window.screen_rect();
        bounds.left == 0 && bounds.top == 0
    });
    let screen_index = screen.unwrap_or(primary.min(app.overlay.screens.len().saturating_sub(1)));
    let overlay_hwnd = app.overlay.screens[screen_index].window.hwnd;
    app.route(overlay_hwnd, Event::MouseMove(2600, 1200));
    pump(&mut app, 12);
    if let Some(frame) = compose("overlay-hover", &app.overlay.screens[screen_index].window) {
        write(folder, "overlay-hover", &frame);
        if let Some(cursor) = with_cursor(&frame, (2600, 1200), 144) {
            write(folder, "overlay-cursor", &cursor);
        }
    }
    drag(&mut app, overlay_hwnd, (1250, 520), (2350, 1260), false);
    pump(&mut app, 10);
    save(folder, "overlay-drag", &app.overlay.screens[screen_index].window, true);
    press(&mut app, overlay_hwnd, 2350, 1260, false);
    pump(&mut app, 8);
    save(folder, "overlay-flight", &app.overlay.screens[screen_index].window, true);
    pump(&mut app, 40);
    if let Some(window) = app.toast.window.as_ref() {
        save(folder, "toast-snip", window, false);
    }
    app.note("Copied 3 lines of text", "The quick brown fox jumps over the lazy dog");
    pump(&mut app, 30);
    if let Some(window) = app.toast.window.as_ref() {
        save(folder, "toast-note", window, false);
    }

    let apps = ["chrome.exe", "Code.exe", "Discord.exe", "explorer.exe", "Spotify.exe"];
    let sizes = [(900, 560), (1400, 800), (520, 900), (1200, 300), (800, 800), (1600, 1000), (640, 420), (1100, 700)];
    app.context.settings.preview = false;
    for (i, (width, height)) in sizes.iter().enumerate() {
        let x = 100 + (i as i32 * 377) % 2400;
        let y = 120 + (i as i32 * 211) % 900;
        let area = RECT { left: x, top: y, right: x + width, bottom: y + height };
        let info = SnipInfo {
            time: LocalTime::now(),
            width: *width as u32,
            height: *height as u32,
            app: apps[i % apps.len()].into(),
            title: format!("Window {}", i + 1),
        };
        let captured = Captured {
            image: sample(area),
            info,
            screen_rect: area,
            mode: SnipMode::Rectangle,
            purpose: Purpose::Snip,
            follow: Follow::Default,
        };
        app.captured(captured);
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    while !app.snips.is_empty() && Instant::now() < deadline {
        pump(&mut app, 1);
    }
    app.context.settings.preview = true;
    app.run_command(Command::OpenHistory);
    pump(&mut app, 40);
    if let Some(gallery) = app.gallery.as_ref() {
        save(folder, "gallery", &gallery.window, false);
        let gallery_hwnd = gallery.window.hwnd;
        app.route(gallery_hwnd, Event::MouseMove(260, 330));
        pump(&mut app, 20);
        if let Some(gallery) = app.gallery.as_ref() {
            save(folder, "gallery-hover", &gallery.window, false);
        }
    }
    app.run_command(Command::CloseHistory);

    app.run_command(Command::OpenSettings);
    for page in 0..settings_ui::PAGE_COUNT {
        if let Some(settings_window) = app.settings.as_mut() {
            settings_window.page = page;
            settings_window.window.dirty = true;
        }
        pump(&mut app, 18);
        if let Some(settings_window) = app.settings.as_ref() {
            save(folder, &format!("settings-{page}"), &settings_window.window, false);
        }
    }

    border_shots(&mut app, folder, "border");
    app.context.settings.border_color = "#3A7D8C".into();
    if let Some(settings_window) = app.settings.as_mut() {
        settings_window.page = settings_ui::page::BORDER;
        settings_window.open_color_picker(3, "Color");
    }
    pump(&mut app, 15);
    if let Some(settings_window) = app.settings.as_ref() {
        save(folder, "color-picker", &settings_window.window, false);
    }
    if let Some(settings_window) = app.settings.as_mut() {
        settings_window.window.ui.popup = None;
    }

    let picture = sample(RECT { left: 200, top: 160, right: 1600, bottom: 1000 });
    app.run_command(Command::OpenEditor { image: picture.clone(), id: None });
    pump(&mut app, 20);
    if let Some(editor) = app.editors.last() {
        let editor_hwnd = editor.window.hwnd;
        let (width, height) = (editor.window.width as i32, editor.window.height as i32);
        let (center_x, center_y) = (width / 2, height / 2);
        key(&mut app, editor_hwnd, b'R');
        drag(&mut app, editor_hwnd, (center_x - 420, center_y - 220), (center_x - 60, center_y + 40), true);
        key(&mut app, editor_hwnd, b'A');
        drag(&mut app, editor_hwnd, (center_x + 380, center_y + 260), (center_x + 20, center_y + 60), true);
        key(&mut app, editor_hwnd, b'N');
        drag(&mut app, editor_hwnd, (center_x + 200, center_y - 200), (center_x + 200, center_y - 200), true);
        key(&mut app, editor_hwnd, b'H');
        drag(&mut app, editor_hwnd, (center_x - 380, center_y + 180), (center_x + 100, center_y + 180), true);
        pump(&mut app, 25);
        if let Some(editor) = app.editors.last() {
            save(folder, "editor", &editor.window, false);
        }
        if let Some(editor) = app.editors.last_mut() {
            editor.open_more_colors();
        }
        pump(&mut app, 15);
        if let Some(editor) = app.editors.last() {
            save(folder, "editor-color-picker", &editor.window, false);
        }
    }

    app.run_command(Command::Pin { image: sample(RECT { left: 2000, top: 700, right: 2600, bottom: 1100 }), at: None });
    pump(&mut app, 25);
    if let Some(pin) = app.pins.last() {
        let pin_hwnd = pin.window.hwnd;
        let (width, height) = (pin.window.width as i32, pin.window.height as i32);
        app.route(pin_hwnd, Event::MouseMove(width / 2, height / 2));
        pump(&mut app, 20);
        if let Some(pin) = app.pins.last() {
            save(folder, "pin", &pin.window, false);
        }
    }
    app.open_tray_menu(POINT { x: 3560, y: 2080 });
    pump(&mut app, 20);
    if let Some(menu) = app.popup.as_ref() {
        save(folder, "tray-menu", &menu.window, false);
    }
    app.start_countdown(None, Purpose::Snip, 5);
    pump(&mut app, 25);
    if let Some(countdown) = app.countdown.as_ref() {
        save(folder, "countdown", &countdown.window, false);
    }
    if let Some(countdown) = app.countdown.as_mut() {
        countdown.cancel = true;
    }
    pump(&mut app, 2);

    app.context.settings.theme = crate::settings::Theme::Light;
    app.retheme();
    if let Some(settings_window) = app.settings.as_mut() {
        settings_window.page = 0;
        settings_window.window.dirty = true;
    }
    pump(&mut app, 20);
    if let Some(settings_window) = app.settings.as_ref() {
        save(folder, "light-settings", &settings_window.window, false);
    }
    border_shots(&mut app, folder, "light-border");
    app.note("Saved", "Snip 2026-12-14 21.30.05.png");
    pump(&mut app, 30);
    if let Some(window) = app.toast.window.as_ref() {
        save(folder, "light-toast", window, false);
    }
    app.run_command(Command::OpenHistory);
    pump(&mut app, 40);
    if let Some(gallery) = app.gallery.as_ref() {
        save(folder, "light-gallery", &gallery.window, false);
    }

    log(&format!("preview done in {:.1} s", started.elapsed().as_secs_f32()));
    0
}
