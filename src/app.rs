// windows and widgets only push a Command
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::DirectComposition::DCompositionWaitForCompositorClock;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::capture::{self, cursor_position, Frozen};
use crate::clipboard;
use crate::editor::Editor;
use crate::export::{self, SnipInfo};
use crate::gallery::Gallery;
use crate::geometry::*;
use crate::graphics::graphics;
use crate::graphics::texture::Texture;
use crate::history::{Entry, History};
use crate::hook::{self, Action};
use crate::image::{Image, BYTES_PER_PIXEL};
use crate::overlay::Overlay;
use crate::pin::Pin;
use crate::settings::{FullScreenScope, Hotkey, ImageFormat, Settings, SnipMode};
use crate::settings_ui::{self, SettingsWindow};
use crate::system::{self, log, LocalTime};
use crate::toast::Toast;
use crate::tray::{self, Header, PopupMenu, Tray};
use crate::ui::animation::speed;
use crate::ui::theme::{self, Theme};
use crate::ui::widgets::{self, icon, MenuItem};
use crate::ui::{color_picker, id, Id, Modifiers};
use crate::window::{self, Event, Style, Window, WindowOptions};
use crate::worker::{self, Done, Finish, Job, Worker};

#[cfg(feature = "preview")]
#[path = "preview.rs"]
pub(crate) mod preview;

const WM_FORWARD: u32 = WM_APP + 9;
const MAIN_TITLE: PCWSTR = w!("RustSnip.Main");
const RESTART_WAIT_SECONDS: u64 = 5;
const INSTANCE_POLL: Duration = Duration::from_millis(100);
const COMPOSITOR_WAIT_MILLISECONDS: u32 = 50;
const LONGEST_SLEEP_MILLISECONDS: u128 = 60_000;
const TEXT_PREVIEW_CHARACTERS: usize = 60;
const COUNTDOWN_WIDTH: f32 = 236.0;
const COUNTDOWN_HEIGHT: f32 = 64.0;
const COUNTDOWN_MARGIN: f32 = 24.0;
const FALLBACK_WORK_AREA: RECT = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
const SETTINGS_SAVE_DELAY: Duration = Duration::from_millis(400);
const SETTINGS_WATCH: Duration = Duration::from_secs(2);
const TRIM_AFTER: Duration = Duration::from_secs(30);
const NIN_SELECT: u32 = WM_USER;
const NIN_KEYSELECT: u32 = WM_USER | 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Snip,
    Text,
    Color,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Follow {
    Default,
    Edit,
    Pin,
    Text,
    SaveAs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryAction {
    Copy,
    Edit,
    Pin,
    Text,
    SaveAs,
    ShowFile,
    Delete,
}

pub struct Captured {
    pub image: Arc<Image>,
    pub info: SnipInfo,
    pub screen_rect: RECT,
    pub mode: SnipMode,
    pub purpose: Purpose,
    pub follow: Follow,
}

pub enum Command {
    Run(Action),
    StartSnip {
        mode: Option<SnipMode>,
        delay: Option<u32>,
        purpose: Purpose,
    },
    Captured(Box<Captured>),
    CopyText(String),
    /// the eyedropper of a color picker
    PickColorFromScreen(Id),
    ColorPicked(Color),
    Notify {
        title: String,
        body: String,
        color: Option<Color>,
    },
    OpenHistory,
    CloseHistory,
    OpenSettings,
    CloseSettings,
    OpenEditor {
        image: Arc<Image>,
        id: Option<String>,
    },
    CloseEditor(HWND),
    Pin {
        image: Arc<Image>,
        at: Option<RECT>,
    },
    PinMenu {
        hwnd: HWND,
        at: POINT,
    },
    PinActualSize(HWND),
    ClosePin(HWND),
    Ocr {
        image: Arc<Image>,
        id: Option<String>,
    },
    SaveAs {
        image: Arc<Image>,
        info: SnipInfo,
    },
    SaveTo {
        image: Arc<Image>,
        path: PathBuf,
    },
    Copy {
        image: Arc<Image>,
        note: bool,
    },
    OpenExternal {
        image: Arc<Image>,
    },
    ShowInFolder(PathBuf),
    OpenFile(PathBuf),
    Delete(Vec<String>),
    ClearHistory,
    History {
        id: String,
        action: HistoryAction,
    },
    RecordHotkey(Option<usize>),
    TogglePause,
    Quit,
    RemoveEverything,
}

pub enum Thumbnail {
    Ready(Rc<Texture>),
    Loading,
    Missing,
}

pub struct Context {
    pub settings: Settings,
    pub theme: Theme,
    pub history: History,
    pub worker: Worker,
    pub commands: Vec<Command>,
    pub main: HWND,
    pub last_region: Option<RECT>,
    pub ocr_languages: Vec<(String, String)>,
    pub settings_changed: bool,
    thumbnails: HashMap<String, Thumbnail>,
}

impl Context {
    pub fn thumbnail(&mut self, id: &str) -> Thumbnail {
        if let Some(thumbnail) = self.thumbnails.get(id) {
            return match thumbnail {
                Thumbnail::Ready(texture) => Thumbnail::Ready(texture.clone()),
                Thumbnail::Loading => Thumbnail::Loading,
                Thumbnail::Missing => Thumbnail::Missing,
            };
        }
        let Some(entry) = self.history.get(id) else { return Thumbnail::Missing };
        let path = self.history.thumbnail_path(entry);
        self.worker.send(Job::Thumbnail { key: id.to_string(), path });
        self.thumbnails.insert(id.to_string(), Thumbnail::Loading);
        Thumbnail::Loading
    }

    fn set_thumbnail(&mut self, id: &str, image: Option<&Image>) {
        let texture = image.and_then(|image| {
            Texture::from_pixels(
                &graphics(),
                image.width,
                image.height,
                &image.pixels,
                image.width * BYTES_PER_PIXEL as u32,
                false,
            )
            .ok()
        });
        let thumbnail = match texture {
            Some(texture) => Thumbnail::Ready(Rc::new(texture)),
            None => Thumbnail::Missing,
        };
        self.thumbnails.insert(id.to_string(), thumbnail);
    }
}

static START: OnceLock<Instant> = OnceLock::new();
/// released before a restart
static INSTANCE: AtomicIsize = AtomicIsize::new(0);

pub fn uptime() -> f32 {
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// a restart is the only reliable fix
pub fn device_lost() {
    log("graphics device lost, restarting");
    unsafe {
        let mutex = INSTANCE.swap(0, Ordering::Relaxed);
        if mutex != 0 {
            let _ = ReleaseMutex(HANDLE(mutex as *mut _));
            let _ = CloseHandle(HANDLE(mutex as *mut _));
        }
    }
    if let Ok(executable) = std::env::current_exe() {
        let _ = std::process::Command::new(executable).arg("--restarted").spawn();
    }
    std::process::exit(0);
}

struct SnipJob {
    image: Arc<Image>,
    info: SnipInfo,
    mode: SnipMode,
    copy: bool,
    history: Option<(String, String)>,
}

struct Landing {
    image: Arc<Image>,
    info: SnipInfo,
    key: String,
    id: Option<String>,
    rect: RECT,
    landed: bool,
    update: Option<(String, Option<String>, Option<PathBuf>)>,
}

struct Countdown {
    window: Window,
    start: Instant,
    seconds: u32,
    mode: Option<SnipMode>,
    purpose: Purpose,
    cancel: bool,
}

pub struct App {
    context: Context,
    overlay: Overlay,
    toast: Toast,
    gallery: Option<Gallery>,
    settings: Option<SettingsWindow>,
    editors: Vec<Editor>,
    pins: Vec<Pin>,
    popup: Option<PopupMenu>,
    tray: Option<Tray>,
    countdown: Option<Countdown>,
    snips: HashMap<String, SnipJob>,
    loads: HashMap<String, (HistoryAction, String)>,
    landing: Option<Landing>,
    after_overlay: Vec<Command>,
    /// the color picker waiting on the screen
    color_for: Option<Id>,
    recording: Option<usize>,
    counter: u64,
    save_at: Option<Instant>,
    settings_modified: Option<SystemTime>,
    settings_checked: Instant,
    overlay_closed_at: Option<Instant>,
    quit: bool,
    remove_everything: bool,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

pub fn run(arguments: &[String]) -> i32 {
    START.get_or_init(Instant::now);
    let forward = Forward::from_arguments(arguments);
    if !take_instance(arguments.iter().any(|argument| argument == "--restarted")) {
        unsafe {
            if let Ok(other) = FindWindowW(window::CLASS, MAIN_TITLE) {
                let _ = PostMessageW(
                    Some(other),
                    WM_FORWARD,
                    WPARAM(forward.unwrap_or(Forward::OpenSettings) as usize),
                    LPARAM(0),
                );
            }
        }
        return 0;
    }
    if arguments.iter().any(|argument| argument == "--quit") {
        return 0;
    }
    if let Err(error) = crate::graphics::initialize() {
        log(&format!("graphics init failed: {error}"));
        return 1;
    }
    window::register_class();
    let main = match window::message_window("RustSnip.Main") {
        Ok(handle) => handle,
        Err(error) => {
            log(&format!("main window failed: {error}"));
            return 1;
        }
    };
    let first_start = !crate::settings::path().exists();
    let app = App::new(main);
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    window::set_modal_tick(modal_tick);
    match forward {
        Some(forward) => {
            with_app(|app| app.forwarded(forward));
        }
        None if first_start => {
            with_app(|app| app.welcome());
        }
        None => {}
    }
    log(&format!("RustSnip {} running", env!("CARGO_PKG_VERSION")));
    main_loop();
    let app = APP.with(|cell| cell.borrow_mut().take());
    let removed_history =
        app.as_ref().filter(|app| app.remove_everything).map(|app| app.context.history.folder.clone());
    drop(app);
    if let Some(history_folder) = removed_history {
        remove_everything(&history_folder);
    }
    0
}

/// keeps the exe and saved snips
fn remove_everything(history_folder: &Path) {
    system::sync_run_at_startup(false);
    let files = [
        crate::settings::path(),
        crate::settings::broken_path(),
        crate::settings::v1_path(),
        system::log_path(),
        system::old_log_path(),
    ];
    for file in files {
        let _ = std::fs::remove_file(file);
    }
    for folder in [history_folder, &temp_folder()] {
        let _ = std::fs::remove_dir_all(folder);
    }
    let _ = std::fs::remove_dir(system::app_folder());
    if let Ok(exe) = std::env::current_exe() {
        system::show_in_folder(&exe);
    }
}

fn temp_folder() -> PathBuf {
    system::app_folder().join("temp")
}

/// the wparam of WM_FORWARD
#[derive(Clone, Copy)]
enum Forward {
    OpenSettings = 1,
    Snip = 2,
    OpenHistory = 3,
    Quit = 4,
    CopyText = 5,
}

impl Forward {
    const ALL: [Forward; 5] =
        [Forward::OpenSettings, Forward::Snip, Forward::OpenHistory, Forward::Quit, Forward::CopyText];

    fn from_arguments(arguments: &[String]) -> Option<Forward> {
        arguments.iter().find_map(|argument| match argument.as_str() {
            "--settings" => Some(Forward::OpenSettings),
            "--snip" => Some(Forward::Snip),
            "--history" => Some(Forward::OpenHistory),
            "--quit" => Some(Forward::Quit),
            "--text" => Some(Forward::CopyText),
            _ => None,
        })
    }

    fn from_code(code: usize) -> Forward {
        Forward::ALL.into_iter().find(|forward| *forward as usize == code).unwrap_or(Forward::OpenSettings)
    }
}

fn take_instance(wait: bool) -> bool {
    unsafe {
        let deadline = Instant::now() + Duration::from_secs(if wait { RESTART_WAIT_SECONDS } else { 0 });
        loop {
            if let Ok(mutex) = CreateMutexW(None, true, w!("Local\\RustSnip.Instance")) {
                if GetLastError() != ERROR_ALREADY_EXISTS {
                    INSTANCE.store(mutex.0 as isize, Ordering::Relaxed);
                    return true;
                }
                let _ = CloseHandle(mutex);
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(INSTANCE_POLL);
        }
    }
}

fn with_app<R>(run: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut slot| slot.as_mut().map(run)))
}

/// draws during a drag or resize
fn modal_tick() {
    with_app(|app| app.tick());
}

fn main_loop() {
    let mut message = MSG::default();
    loop {
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                if message.message == WM_QUIT {
                    return;
                }
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        let Some((quit, busy, wake)) = with_app(|app| {
            app.tick();
            let now = Instant::now();
            (app.quit, app.needs_frame(now), app.next_wake())
        }) else {
            return;
        };
        if quit {
            return;
        }
        unsafe {
            if busy {
                let _ = DCompositionWaitForCompositorClock(None, COMPOSITOR_WAIT_MILLISECONDS);
            } else {
                let timeout = wake.map_or(INFINITE, |deadline| {
                    deadline.saturating_duration_since(Instant::now()).as_millis().min(LONGEST_SLEEP_MILLISECONDS)
                        as u32
                });
                let _ = MsgWaitForMultipleObjectsEx(None, timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
    }
}

fn shutter_wav() -> &'static [u8] {
    const RATE: u32 = 44_100;
    const SECONDS: f32 = 0.12;
    // numerical recipes lcg
    const LCG_MULTIPLIER: u32 = 1_664_525;
    const LCG_INCREMENT: u32 = 1_013_904_223;
    // top bits fill the mantissa
    const MANTISSA_BITS: u32 = 23;
    const DROPPED_BITS: u32 = u32::BITS - MANTISSA_BITS;
    const SMOOTHING: f32 = 0.35;
    const OPEN_DECAY_SECONDS: f32 = 0.006;
    const CLOSE_AT_SECONDS: f32 = 0.055;
    const CLOSE_LEVEL: f32 = 0.6;
    const CLOSE_DECAY_SECONDS: f32 = 0.008;
    // 16 bit mono wav header
    const HEADER_LENGTH: usize = 44;
    const RIFF_HEADER_REST: u32 = 36;
    const FMT_LENGTH: u32 = 16;
    const BITS_PER_SAMPLE: u16 = 16;
    static WAV: OnceLock<Vec<u8>> = OnceLock::new();
    WAV.get_or_init(|| {
        let sample_count = (RATE as f32 * SECONDS) as usize;
        let mut seed = 0x1234_5678u32;
        let mut smoothed = 0.0f32;
        let mut samples = Vec::with_capacity(sample_count);
        for i in 0..sample_count {
            let seconds = i as f32 / RATE as f32;
            seed = seed.wrapping_mul(LCG_MULTIPLIER).wrapping_add(LCG_INCREMENT);
            let noise = (seed >> DROPPED_BITS) as f32 / (1u32 << MANTISSA_BITS) as f32 * 2.0 - 1.0;
            smoothed += SMOOTHING * (noise - smoothed);
            let opening = (-seconds / OPEN_DECAY_SECONDS).exp();
            let closing = if seconds > CLOSE_AT_SECONDS {
                CLOSE_LEVEL * (-(seconds - CLOSE_AT_SECONDS) / CLOSE_DECAY_SECONDS).exp()
            } else {
                0.0
            };
            let value = (noise - smoothed) * (opening + closing) * 0.5;
            samples.push((value.clamp(-1.0, 1.0) * i16::MAX as f32) as i16);
        }
        let data_length = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(HEADER_LENGTH + data_length as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(RIFF_HEADER_REST + data_length).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&FMT_LENGTH.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&RATE.to_le_bytes());
        wav.extend_from_slice(&(RATE * 2).to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&BITS_PER_SAMPLE.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_length.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    })
}

fn text_preview(text: &str) -> String {
    text.lines().next().unwrap_or("").chars().take(TEXT_PREVIEW_CHARACTERS).collect()
}

fn work_rect_at(point: POINT) -> (RECT, f32) {
    let monitors = capture::monitors();
    match capture::monitor_at(&monitors, point.x, point.y) {
        Some(monitor) => (monitor.work, monitor.scale),
        None => (FALLBACK_WORK_AREA, 1.0),
    }
}

fn centered_rect(width: f32, height: f32) -> RECT {
    const MAX_WORK_SHARE: f32 = 0.92;
    let (work, scale) = work_rect_at(cursor_position());
    let (work_width, work_height) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    let (pixel_width, pixel_height) =
        ((width * scale).min(work_width * MAX_WORK_SHARE), (height * scale).min(work_height * MAX_WORK_SHARE));
    let x = work.left as f32 + (work_width - pixel_width) / 2.0;
    let y = work.top as f32 + (work_height - pixel_height) / 2.0;
    RECT { left: x as i32, top: y as i32, right: (x + pixel_width) as i32, bottom: (y + pixel_height) as i32 }
}

fn editor_rect(image: &Image) -> RECT {
    const MIN_WIDTH: f32 = 960.0;
    const MIN_HEIGHT: f32 = 640.0;
    let (_, scale) = work_rect_at(cursor_position());
    let pad = 2.0 * crate::editor::FIT_MARGIN;
    let width = (image.width as f32 / scale + pad).max(MIN_WIDTH);
    let height = (image.height as f32 / scale + pad + crate::frame::TITLE_HEIGHT + crate::editor::TOOLBAR_HEIGHT)
        .max(MIN_HEIGHT);
    centered_rect(width, height)
}

fn mode_name(mode: SnipMode) -> String {
    format!("{mode:?}").to_lowercase()
}

fn file_label(path: &std::path::Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

impl App {
    fn new(main: HWND) -> App {
        let settings = Settings::load();
        let theme = Theme::new(&settings);
        let mut history = History::load();
        let worker = Worker::start(main);
        let old = history.prune(settings.history_limit, settings.history_days);
        if !old.is_empty() {
            worker.send(Job::Delete(old));
        }
        hook::configure(&settings);
        if !window::headless() {
            hook::start(main);
            clipboard::set_owner(main);
            system::sync_run_at_startup(settings.run_at_startup);
        }
        let context = Context {
            theme,
            history,
            worker,
            commands: Vec::new(),
            main,
            last_region: None,
            ocr_languages: crate::ocr::languages(),
            settings_changed: false,
            thumbnails: HashMap::new(),
            settings,
        };
        let mut app = App {
            context,
            overlay: Overlay::new(),
            toast: Toast::new(),
            gallery: None,
            settings: None,
            editors: Vec::new(),
            pins: Vec::new(),
            popup: None,
            tray: None,
            countdown: None,
            snips: HashMap::new(),
            loads: HashMap::new(),
            landing: None,
            after_overlay: Vec::new(),
            color_for: None,
            recording: None,
            counter: 0,
            save_at: None,
            settings_modified: Settings::modified(),
            settings_checked: Instant::now(),
            overlay_closed_at: None,
            quit: false,
            remove_everything: false,
        };
        app.sync_tray();
        app
    }

    fn tray_tip(&self) -> String {
        if hook::paused() {
            "RustSnip: shortcuts paused".into()
        } else if self.context.settings.key_snip.is_set() {
            format!("RustSnip: {} to snip", self.context.settings.key_snip.label())
        } else {
            "RustSnip".into()
        }
    }

    fn sync_tray(&mut self) {
        if self.context.settings.tray_icon && !window::headless() {
            let tip = self.tray_tip();
            self.tray.get_or_insert_with(|| Tray::new(self.context.main)).show(&tip);
        } else {
            self.tray = None;
        }
    }

    fn next_key(&mut self, prefix: &str) -> String {
        self.counter += 1;
        format!("{prefix}:{}", self.counter)
    }

    fn note(&mut self, title: &str, body: &str) {
        self.toast.note(&mut self.context, title, body, None, false);
    }

    fn welcome(&mut self) {
        let body = format!("Press {} to snip", self.context.settings.key_snip.label());
        self.note("RustSnip is running", &body);
    }

    fn error(&mut self, title: &str, body: &str) {
        log(&format!("{title}: {body}"));
        self.toast.note(&mut self.context, title, body, None, true);
    }

    fn needs_frame(&self, now: Instant) -> bool {
        self.overlay.needs_frame(now)
            || self.toast.needs_frame(now)
            || self.gallery.as_ref().is_some_and(|gallery| gallery.window.needs_frame(now))
            || self.settings.as_ref().is_some_and(|settings_window| settings_window.window.needs_frame(now))
            || self.editors.iter().any(|editor| editor.window.needs_frame(now))
            || self.pins.iter().any(|pin| pin.window.needs_frame(now) || pin.closing.is_some())
            || self.popup.as_ref().is_some_and(|popup| popup.window.needs_frame(now))
            || self.countdown.is_some()
    }

    fn next_wake(&self) -> Option<Instant> {
        let every = self.glass_every();
        let mut wakes = vec![
            self.overlay.next_wake(),
            self.toast.next_wake(),
            self.save_at,
            Some(self.settings_checked + SETTINGS_WATCH),
            self.overlay_closed_at.map(|closed_at| closed_at + TRIM_AFTER),
        ];
        for window in self.glass_windows() {
            wakes.push(window.next_wake());
            wakes.push(window.backdrop_due(every));
        }
        for pin in &self.pins {
            wakes.push(pin.window.next_wake());
        }
        wakes.into_iter().flatten().min()
    }

    fn glass_every(&self) -> Duration {
        self.context.settings.glass_refresh()
    }

    fn glass_windows(&self) -> Vec<&Window> {
        let mut list: Vec<&Window> = Vec::new();
        if let Some(gallery) = &self.gallery {
            list.push(&gallery.window);
        }
        if let Some(settings_window) = &self.settings {
            list.push(&settings_window.window);
        }
        list.extend(self.editors.iter().map(|editor| &editor.window));
        list
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        for (hwnd, event) in window::take_events() {
            self.route(hwnd, event);
        }
        self.run_commands();

        self.overlay.tick(&mut self.context);
        self.run_commands();
        if !self.overlay.active() {
            if self.overlay_closed_at.is_none() {
                self.overlay_closed_at = Some(now);
            }
            if let Some(landing) = self.landing.take() {
                self.toast.show_snip(
                    &mut self.context,
                    landing.image,
                    landing.info,
                    landing.key.clone(),
                    landing.id,
                    &landing.rect,
                    landing.landed,
                );
                if let Some((title, detail, saved)) = landing.update {
                    self.toast.update_snip(&landing.key, Some(title), detail, saved);
                }
            }
            let waiting = std::mem::take(&mut self.after_overlay);
            self.context.commands.extend(waiting);
            self.run_commands();
        } else {
            self.overlay_closed_at = None;
        }
        if self.overlay_closed_at.is_some_and(|closed_at| now.duration_since(closed_at) > TRIM_AFTER) {
            self.overlay.trim();
            self.overlay_closed_at = None;
        }

        self.tick_countdown();
        self.toast.tick(&mut self.context);
        self.render_windows(now);
        self.run_commands();
        self.housekeeping(now);
    }

    fn render_windows(&mut self, now: Instant) {
        let every = self.glass_every();
        let live = self.context.settings.glass_live;
        let stale = |window: &Window| live && window.backdrop_due(every).is_some_and(|due| due <= now);
        if let Some(gallery) = self.gallery.as_mut() {
            if gallery.window.needs_frame(now) || stale(&gallery.window) {
                gallery.render(&mut self.context);
            }
        }
        if let Some(settings_window) = self.settings.as_mut() {
            if settings_window.window.needs_frame(now) || stale(&settings_window.window) {
                settings_window.render(&mut self.context);
            }
        }
        for editor in &mut self.editors {
            if editor.window.needs_frame(now) || stale(&editor.window) {
                editor.render(&mut self.context);
            }
        }
        for pin in &mut self.pins {
            if pin.window.needs_frame(now) || pin.closing.is_some() {
                pin.render(&mut self.context);
            }
        }
        let mut i = 0;
        while i < self.pins.len() {
            if self.pins[i].closed() {
                let mut pin = self.pins.remove(i);
                pin.window.destroy();
            } else {
                i += 1;
            }
        }
        if let Some(popup) = self.popup.as_mut() {
            if popup.window.needs_frame(now) {
                popup.render(&mut self.context);
            }
            if popup.gone {
                let mut popup = self.popup.take().unwrap();
                popup.window.destroy();
            }
        }
    }

    fn route(&mut self, hwnd: HWND, event: Event) {
        if hwnd == self.context.main {
            if let Event::App { message, wparam, lparam } = event {
                self.app_message(message, wparam, lparam);
            }
            return;
        }
        for screen in &mut self.overlay.screens {
            if screen.window.hwnd == hwnd {
                if !matches!(event, Event::Close) {
                    screen.window.handle(&event);
                }
                return;
            }
        }
        if let Some(window) = self.toast.window.as_mut().filter(|candidate| candidate.hwnd == hwnd) {
            window.handle(&event);
            return;
        }
        if let Some(gallery) = self.gallery.as_mut().filter(|candidate| candidate.window.hwnd == hwnd) {
            if matches!(event, Event::Close) {
                self.context.commands.push(Command::CloseHistory);
            } else {
                gallery.handle(&event);
            }
            return;
        }
        if let Some(settings_window) = self.settings.as_mut().filter(|candidate| candidate.window.hwnd == hwnd) {
            if matches!(event, Event::Close) {
                self.context.commands.push(Command::CloseSettings);
                return;
            }
            settings_window.handle(&event);
            if matches!(event, Event::Focus(false)) && self.recording.is_some() {
                self.stop_recording();
            }
            return;
        }
        if let Some(editor) = self.editors.iter_mut().find(|candidate| candidate.window.hwnd == hwnd) {
            if matches!(event, Event::Close) {
                self.context.commands.push(Command::CloseEditor(hwnd));
            } else {
                editor.handle(&event);
            }
            return;
        }
        if let Some(pin) = self.pins.iter_mut().find(|candidate| candidate.window.hwnd == hwnd) {
            if matches!(event, Event::Close) {
                self.context.commands.push(Command::ClosePin(hwnd));
            } else {
                pin.handle(&event);
            }
            return;
        }
        if let Some(popup) = self.popup.as_mut().filter(|candidate| candidate.window.hwnd == hwnd) {
            popup.handle(&event);
            return;
        }
        if let Some(countdown) = self.countdown.as_mut().filter(|candidate| candidate.window.hwnd == hwnd) {
            countdown.window.handle(&event);
        }
    }

    fn app_message(&mut self, message: u32, wparam: usize, lparam: isize) {
        match message {
            hook::WM_HOTKEY_ACTION => {
                if let Some(action) = Action::ALL.get(wparam) {
                    self.run_action(*action);
                }
            }
            hook::WM_OVERLAY_KEY => {
                let modifiers = Modifiers {
                    ctrl: lparam & hook::OVERLAY_CTRL != 0,
                    shift: lparam & hook::OVERLAY_SHIFT != 0,
                    alt: lparam & hook::OVERLAY_ALT != 0,
                    win: false,
                };
                self.overlay.key(wparam as u16, modifiers, &mut self.context);
            }
            hook::WM_RECORDED => self.recorded(hook::unpack(wparam)),
            worker::WM_WORKER => {
                for done in self.context.worker.take() {
                    self.done(done);
                }
            }
            tray::WM_TRAY => self.tray_event(wparam, lparam),
            WM_FORWARD => self.forwarded(Forward::from_code(wparam)),
            WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => self.retheme(),
            taskbar_created if self.tray.as_ref().is_some_and(|tray| tray.created_message == taskbar_created) => {
                let tip = self.tray_tip();
                if let Some(tray) = self.tray.as_mut() {
                    tray.restore(&tip);
                }
            }
            _ => {}
        }
    }

    fn forwarded(&mut self, forward: Forward) {
        match forward {
            Forward::Snip => self.run_action(Action::Snip),
            Forward::OpenHistory => self.context.commands.push(Command::OpenHistory),
            Forward::Quit => self.quit = true,
            Forward::CopyText => self.run_action(Action::Text),
            Forward::OpenSettings => self.context.commands.push(Command::OpenSettings),
        }
    }

    fn tray_event(&mut self, wparam: usize, lparam: isize) {
        let event = (lparam & 0xFFFF) as u32;
        let at = POINT { x: window::low_word(wparam as isize), y: window::high_word(wparam as isize) };
        match event {
            NIN_SELECT | NIN_KEYSELECT => self.run_action(Action::Snip),
            WM_CONTEXTMENU => self.open_tray_menu(at),
            _ => {}
        }
    }

    fn open_tray_menu(&mut self, at: POINT) {
        let settings = &self.context.settings;
        let hint = |hotkey: &Hotkey| if hotkey.is_set() { hotkey.label() } else { String::new() };
        let snip_hint = if settings.key_snip.is_set() {
            settings.key_snip.label()
        } else if settings.print_screen {
            "PrtSc".into()
        } else {
            String::new()
        };
        let entries = vec![
            (MenuItem::new("New snip").glyph(icon::CLIPPING).hint(snip_hint), Command::Run(Action::Snip)),
            (
                MenuItem::new("Full screen").glyph(SnipMode::FullScreen.icon()).hint(hint(&settings.key_full_screen)),
                Command::Run(Action::FullScreen),
            ),
            (
                MenuItem::new("Window").glyph(SnipMode::Window.icon()).hint(hint(&settings.key_window)),
                Command::Run(Action::Window),
            ),
            (MenuItem::new("Copy text").glyph(icon::TEXT).hint(hint(&settings.key_text)), Command::Run(Action::Text)),
            (
                MenuItem::new("Pick a color").glyph(icon::EYEDROPPER).hint(hint(&settings.key_color)),
                Command::Run(Action::Color),
            ),
            (
                MenuItem::new("Pin the clipboard").glyph(icon::PIN).hint(hint(&settings.key_pin_clipboard)),
                Command::Run(Action::PinClipboard),
            ),
            (
                MenuItem::new("History").glyph(icon::HISTORY).hint(hint(&settings.key_history)).separator(),
                Command::OpenHistory,
            ),
            (MenuItem::new("Settings").glyph(icon::SETTINGS), Command::OpenSettings),
            (
                MenuItem::new("Pause shortcuts").glyph(icon::KEYBOARD).checked(hook::paused()).separator(),
                Command::TogglePause,
            ),
            (MenuItem::new("Quit RustSnip").glyph(icon::CLOSE), Command::Quit),
        ];
        let count = self.context.history.entries.len();
        let detail = if hook::paused() {
            "Shortcuts paused".to_string()
        } else if count == 1 {
            "1 snip".to_string()
        } else {
            format!("{count} snips")
        };
        let header = Header { title: "RustSnip".into(), detail };
        self.open_popup(at, Some(header), entries);
    }

    fn open_popup(&mut self, at: POINT, header: Option<Header>, entries: Vec<(MenuItem, Command)>) {
        if let Some(mut old) = self.popup.take() {
            old.window.destroy();
        }
        self.popup = PopupMenu::open(&mut self.context, at, header, entries);
    }

    fn retheme(&mut self) {
        self.context.theme = Theme::new(&self.context.settings);
        self.mark_all();
    }

    fn mark_all(&mut self) {
        if let Some(gallery) = self.gallery.as_mut() {
            gallery.window.dirty = true;
        }
        if let Some(settings_window) = self.settings.as_mut() {
            settings_window.window.dirty = true;
        }
        for editor in &mut self.editors {
            editor.window.dirty = true;
        }
        for pin in &mut self.pins {
            pin.window.dirty = true;
        }
        if let Some(window) = self.toast.window.as_mut() {
            window.dirty = true;
        }
    }

    fn run_action(&mut self, action: Action) {
        match action {
            Action::Snip => self.start_snip(None, None, Purpose::Snip),
            Action::FullScreen => self.start_snip(Some(SnipMode::FullScreen), None, Purpose::Snip),
            Action::Window => self.start_snip(Some(SnipMode::Window), None, Purpose::Snip),
            Action::Text => self.start_snip(None, None, Purpose::Text),
            Action::Color => self.start_snip(None, None, Purpose::Color),
            Action::Repeat => self.repeat_region(),
            Action::History => {
                if self.gallery.is_some() {
                    self.context.commands.push(Command::CloseHistory);
                } else {
                    self.context.commands.push(Command::OpenHistory);
                }
            }
            Action::PinClipboard => match clipboard::get_image() {
                Some(image) => self.context.commands.push(Command::Pin { image: Arc::new(image), at: None }),
                None => self.note("Nothing to pin", "The clipboard has no picture in it"),
            },
        }
    }

    fn start_snip(&mut self, mode: Option<SnipMode>, delay: Option<u32>, purpose: Purpose) {
        self.color_for = None;
        if let Some(popup) = self.popup.as_mut() {
            popup.window.hide();
            popup.gone = true;
        }
        if let Some(countdown) = self.countdown.take() {
            let mut countdown = countdown;
            countdown.window.destroy();
            if delay.is_none() {
                self.snip_now(countdown.mode, countdown.purpose);
                return;
            }
        }
        let delay = delay.unwrap_or(if purpose == Purpose::Snip { self.context.settings.delay } else { 0 });
        if delay > 0 {
            self.start_countdown(mode, purpose, delay);
        } else if !self.overlay.active() {
            self.snip_now(mode, purpose);
        }
    }

    fn snip_now(&mut self, mode: Option<SnipMode>, purpose: Purpose) {
        let started = Instant::now();
        let Some(frozen) = capture::freeze(self.context.settings.include_cursor) else {
            self.error("Couldn't capture the screen", "See rustsnip.log for details");
            return;
        };
        log(&format!("screen frozen in {} ms", started.elapsed().as_millis()));
        if mode == Some(SnipMode::FullScreen) && purpose == Purpose::Snip {
            self.full_screen(frozen);
            return;
        }
        let mode = mode.unwrap_or(self.context.settings.mode);
        self.overlay.open(&mut self.context, frozen, mode, purpose);
    }

    fn full_screen(&mut self, frozen: Frozen) {
        let cursor = cursor_position();
        let area = match self.context.settings.full_screen_scope {
            FullScreenScope::AllMonitors => None,
            FullScreenScope::CurrentMonitor => {
                capture::monitor_at(&frozen.monitors, cursor.x, cursor.y).map(|monitor| monitor.rect)
            }
        };
        let region = area.unwrap_or(RECT {
            left: frozen.origin.x,
            top: frozen.origin.y,
            right: frozen.origin.x + frozen.image.width as i32,
            bottom: frozen.origin.y + frozen.image.height as i32,
        });
        let image = frozen.image.crop(
            region.left - frozen.origin.x,
            region.top - frozen.origin.y,
            (region.right - region.left) as u32,
            (region.bottom - region.top) as u32,
        );
        self.direct_capture(&frozen, image, region, SnipMode::FullScreen);
    }

    fn repeat_region(&mut self) {
        let Some(region) = self.context.last_region else {
            self.start_snip(None, None, Purpose::Snip);
            return;
        };
        if self.overlay.active() {
            return;
        }
        let Some(frozen) = capture::freeze(self.context.settings.include_cursor) else { return };
        let virtual_screen = RECT {
            left: frozen.origin.x,
            top: frozen.origin.y,
            right: frozen.origin.x + frozen.image.width as i32,
            bottom: frozen.origin.y + frozen.image.height as i32,
        };
        let region = capture::intersect(&region, &virtual_screen);
        if capture::is_empty(&region) {
            self.note("That area is gone", "The last snip's spot is off every screen now");
            return;
        }
        let image = frozen.image.crop(
            region.left - frozen.origin.x,
            region.top - frozen.origin.y,
            (region.right - region.left) as u32,
            (region.bottom - region.top) as u32,
        );
        self.direct_capture(&frozen, image, region, SnipMode::Rectangle);
    }

    fn direct_capture(&mut self, frozen: &Frozen, image: Image, region: RECT, mode: SnipMode) {
        let foreground = frozen.foreground.as_ref();
        let info = SnipInfo {
            time: LocalTime::now(),
            width: image.width,
            height: image.height,
            app: foreground.map(|window| window.app.clone()).unwrap_or_default(),
            title: foreground.map(|window| window.title.clone()).unwrap_or_default(),
        };
        self.context.last_region = Some(region);
        let captured = Captured {
            image: Arc::new(image),
            info,
            screen_rect: region,
            mode,
            purpose: Purpose::Snip,
            follow: Follow::Default,
        };
        self.captured(captured);
    }

    fn start_countdown(&mut self, mode: Option<SnipMode>, purpose: Purpose, seconds: u32) {
        const TOP_GAP: f32 = 12.0;
        let (work, scale) = work_rect_at(cursor_position());
        let (width, height) =
            ((COUNTDOWN_WIDTH + 2.0 * COUNTDOWN_MARGIN) * scale, (COUNTDOWN_HEIGHT + 2.0 * COUNTDOWN_MARGIN) * scale);
        let x = (work.left + work.right) as f32 / 2.0 - width / 2.0;
        let y = work.top as f32 + TOP_GAP * scale;
        let placement = RECT { left: x as i32, top: y as i32, right: (x + width) as i32, bottom: (y + height) as i32 };
        let options = WindowOptions {
            title: "RustSnip countdown".into(),
            style: Style::Card,
            rect: placement,
            topmost: true,
            min_dips: (0.0, 0.0),
            exclude_from_capture: true,
        };
        let Ok(mut window) = Window::new(options) else {
            self.snip_now(mode, purpose);
            return;
        };
        window.frozen_backdrop = true;
        window.refresh_backdrop(true, Duration::ZERO);
        window.show(false);
        self.countdown = Some(Countdown { window, start: Instant::now(), seconds, mode, purpose, cancel: false });
    }

    fn tick_countdown(&mut self) {
        const SLIDE: f32 = 10.0;
        const RING_INSET: f32 = 34.0;
        const RING_RADIUS: f32 = 20.0;
        const RING_STROKE: f32 = 3.0;
        const TEXT_LEFT: f32 = 66.0;
        const TEXT_RIGHT: f32 = 14.0;
        const HEADING_TOP: f32 = 13.0;
        const HEADING_HEIGHT: f32 = 20.0;
        const HINT_TOP: f32 = HEADING_TOP + HEADING_HEIGHT;
        const HINT_HEIGHT: f32 = 18.0;
        let Some(countdown) = self.countdown.as_mut() else { return };
        let elapsed = countdown.start.elapsed().as_secs_f32();
        let total = countdown.seconds as f32;
        if elapsed >= total || countdown.cancel {
            let countdown = self.countdown.take().unwrap();
            let mut window = countdown.window;
            window.destroy();
            if !countdown.cancel {
                self.snip_now(countdown.mode, countdown.purpose);
            }
            return;
        }
        let theme = self.context.theme.clone();
        let left = total - elapsed;
        let mut cancel = false;
        countdown.window.frame(&theme, |ui| {
            let card = ui.painter.bounds().shrink(COUNTDOWN_MARGIN);
            let appear = ui.spring_from(id("count"), 0, 0.0, 1.0, speed::SMOOTH);
            let card = card.offset(point(0.0, (1.0 - appear) * -SLIDE));
            ui.painter.glass(card, card.height() / 2.0, &theme.bar, appear);
            let response = ui.interact(id("count-card"), card);
            let ring_center = point(card.x0 + RING_INSET, card.center().y);
            widgets::ring(ui, ring_center, RING_RADIUS, left / total, RING_STROKE, theme.accent.alpha(appear));
            let label = format!("{}", left.ceil() as u32);
            ui.painter.text(
                &label,
                Rect::centered(ring_center, 2.0 * RING_RADIUS, 2.0 * RING_RADIUS),
                &theme::SUBTITLE.center(),
                theme.text.alpha(appear),
            );
            ui.painter.text(
                "Snipping soon",
                rect_at(
                    card.x0 + TEXT_LEFT,
                    card.y0 + HEADING_TOP,
                    card.width() - (TEXT_LEFT + TEXT_RIGHT),
                    HEADING_HEIGHT,
                ),
                &theme::BODY_STRONG,
                theme.text.alpha(appear),
            );
            ui.painter.text(
                "Click here to cancel",
                rect_at(card.x0 + TEXT_LEFT, card.y0 + HINT_TOP, card.width() - (TEXT_LEFT + TEXT_RIGHT), HINT_HEIGHT),
                &theme::CAPTION,
                theme.text2.alpha(appear),
            );
            cancel = response.clicked;
            ui.animate();
        });
        countdown.cancel |= cancel;
    }

    fn post_process(&self, image: Arc<Image>, region: &RECT) -> Arc<Image> {
        const SCALED_ABOVE: f32 = 1.01;
        let settings = &self.context.settings;
        let mut processed = None;
        if settings.scale_to_100 {
            let monitors = capture::monitors();
            let (center_x, center_y) = ((region.left + region.right) / 2, (region.top + region.bottom) / 2);
            let scale = capture::monitor_at(&monitors, center_x, center_y).map_or(1.0, |monitor| monitor.scale);
            if scale > SCALED_ABOVE {
                let (width, height) = (
                    (image.width as f32 / scale).round().max(1.0) as u32,
                    (image.height as f32 / scale).round().max(1.0) as u32,
                );
                processed = Some(image.resize(width, height));
            }
        }
        if settings.border {
            processed = Some(crate::border::apply(processed.as_ref().unwrap_or(&image), settings));
        }
        processed.map(Arc::new).unwrap_or(image)
    }

    fn new_snip_id(&self) -> String {
        let base = History::new_id();
        let mut id = base.clone();
        let mut attempt = 1;
        while self.snips.contains_key(&id) || self.context.history.get(&id).is_some() {
            attempt += 1;
            id = format!("{base}-{attempt}");
        }
        id
    }

    fn captured(&mut self, captured: Captured) {
        let image = self.post_process(captured.image, &captured.screen_rect);
        let mut info = captured.info;
        info.width = image.width;
        info.height = image.height;
        if captured.purpose == Purpose::Text || captured.follow == Follow::Text {
            self.ocr(image, None);
            return;
        }
        if self.context.settings.sound {
            unsafe {
                let _ = PlaySoundW(
                    PCWSTR(shutter_wav().as_ptr() as *const u16),
                    None,
                    SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
                );
            }
        }
        let settings = &self.context.settings;
        let id = self.new_snip_id();
        let copy = settings.copy && captured.follow != Follow::Pin;
        let history = settings.history.then(|| History::files_for(&id));
        let save = settings.auto_save.then(|| {
            (export::auto_save_path(settings, &info), settings.format, settings.jpeg_quality, settings.png_level)
        });
        let files = history
            .as_ref()
            .map(|(file, thumbnail)| (self.context.history.path(file), self.context.history.path(thumbnail)));
        self.context.worker.send(Job::Finish(Finish {
            id: id.clone(),
            image: image.clone(),
            clipboard: copy,
            history: files,
            save,
        }));
        let hist_id = history.is_some().then(|| id.clone());
        self.snips.insert(
            id.clone(),
            SnipJob { image: image.clone(), info: info.clone(), mode: captured.mode, copy, history },
        );

        match captured.follow {
            Follow::Edit => self.open_editor(image, info, None),
            Follow::Pin => self.context.commands.push(Command::Pin { image, at: Some(captured.screen_rect) }),
            Follow::SaveAs => self.after_overlay.push(Command::SaveAs { image, info }),
            _ => {
                if self.context.settings.open_editor {
                    self.open_editor(image, info, None);
                } else if self.context.settings.preview {
                    let landing = Landing {
                        image,
                        info,
                        key: id,
                        id: hist_id,
                        rect: captured.screen_rect,
                        landed: self.overlay.active(),
                        update: None,
                    };
                    if self.overlay.active() {
                        self.landing = Some(landing);
                    } else {
                        self.toast.show_snip(
                            &mut self.context,
                            landing.image,
                            landing.info,
                            landing.key,
                            landing.id,
                            &landing.rect,
                            false,
                        );
                    }
                }
            }
        }
    }

    fn ocr(&mut self, image: Arc<Image>, id: Option<String>) {
        let key = match id {
            Some(i) => format!("ocr:{i}"),
            None => "ocr".into(),
        };
        let settings = &self.context.settings;
        self.context.worker.send(Job::Ocr {
            key,
            image,
            language: settings.ocr_language.clone(),
            line_breaks: settings.ocr_line_breaks,
        });
    }

    fn open_editor(&mut self, image: Arc<Image>, info: SnipInfo, saved: Option<PathBuf>) {
        let placement = editor_rect(&image);
        match Editor::new(&self.context, image, info, saved, placement) {
            Some(mut editor) => {
                editor.render(&mut self.context);
                editor.window.show(true);
                self.editors.push(editor);
            }
            None => self.error("Couldn't open the editor", "See rustsnip.log for details"),
        }
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::Finished { id, png, dib, thumbnail, bytes, saved, history_ok } => {
                self.finished(id, png, dib, thumbnail, bytes, saved, history_ok)
            }
            Done::Thumbnail { key, image } => {
                self.context.set_thumbnail(&key, image.as_ref());
                if let Some(gallery) = self.gallery.as_mut() {
                    gallery.window.dirty = true;
                }
            }
            Done::Loaded { key, image } => {
                let Some((action, id)) = self.loads.remove(&key) else { return };
                match image {
                    Ok(image) => self.history_with_image(action, &id, Arc::new(image)),
                    Err(error) => self.error("Couldn't open that snip", &error),
                }
            }
            Done::Ocr { key, text } => match text {
                Ok(text) if text.trim().is_empty() => self.note("No text found", "Try a bigger or sharper area"),
                Ok(text) => {
                    if let Some(id) = key.strip_prefix("ocr:") {
                        if let Some(entry) = self.context.history.get_mut(id) {
                            entry.text = Some(text.clone());
                            self.context.history.write_index();
                        }
                    }
                    if clipboard::set_text(&text) {
                        let lines = text.lines().count();
                        let first = text_preview(&text);
                        let title =
                            if lines > 1 { format!("Copied {lines} lines of text") } else { "Copied the text".into() };
                        self.note(&title, &first);
                    } else {
                        self.error("Couldn't copy the text", "The clipboard is busy, try again");
                    }
                }
                Err(error) => self.error("Couldn't read the text", &error),
            },
            Done::Saved { key, result } => match result {
                Ok(path) if key == "external" => {
                    let app = self.context.settings.external_editor.trim().to_string();
                    system::open_with(if app.is_empty() { "mspaint.exe" } else { &app }, &path);
                }
                Ok(path) => {
                    let name = file_label(&path);
                    self.toast.note(&mut self.context, "Saved", &name, None, false);
                    if let Some(id) = key.strip_prefix("save:") {
                        if let Some(entry) = self.context.history.get_mut(id) {
                            entry.saved = Some(path.to_string_lossy().into_owned());
                            self.context.history.write_index();
                        }
                    }
                }
                Err(error) => self.error("Couldn't save", &error),
            },
            Done::Encoded { key, png, dib } => {
                if let Err(error) = clipboard::set_image(&png, &dib, None) {
                    self.error("Couldn't copy", &error);
                } else if key.starts_with("copy-note") {
                    self.note("Copied to clipboard", "");
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn finished(
        &mut self,
        id: String,
        png: Option<Vec<u8>>,
        dib: Option<Vec<u8>>,
        thumbnail: Option<Image>,
        bytes: u64,
        saved: Option<Result<PathBuf, String>>,
        history_ok: bool,
    ) {
        let Some(job) = self.snips.remove(&id) else { return };
        let saved_path = match saved {
            Some(Ok(path)) => Some(path),
            Some(Err(error)) => {
                self.error("Couldn't save the snip", &error);
                None
            }
            None => None,
        };
        if job.copy {
            if let (Some(png), Some(dib)) = (&png, &dib) {
                let history_file = job.history.as_ref().map(|(file, _)| self.context.history.path(file));
                let file =
                    if self.context.settings.clipboard_file { saved_path.clone().or(history_file) } else { None };
                if let Err(error) = clipboard::set_image(png, dib, file.as_deref()) {
                    self.error("Couldn't copy the snip", &error);
                }
            }
        }
        if let (true, Some((file, thumbnail_file))) = (history_ok, &job.history) {
            let entry = Entry {
                id: id.clone(),
                time: system::unix_milliseconds(),
                width: job.image.width,
                height: job.image.height,
                app: job.info.app.clone(),
                title: job.info.title.clone(),
                file: file.clone(),
                thumbnail: thumbnail_file.clone(),
                saved: saved_path.as_ref().map(|path| path.to_string_lossy().into_owned()),
                text: None,
                bytes,
                mode: mode_name(job.mode),
            };
            self.context.history.add(entry);
            self.context.set_thumbnail(&id, thumbnail.as_ref());
            let settings = &self.context.settings;
            let old = self.context.history.prune(settings.history_limit, settings.history_days);
            if !old.is_empty() {
                self.context.worker.send(Job::Delete(old));
            }
            if let Some(gallery) = self.gallery.as_mut() {
                gallery.window.dirty = true;
            }
        }
        let title = match (job.copy, saved_path.is_some()) {
            (true, true) => "Copied and saved",
            (true, false) => "Copied to clipboard",
            (false, true) => "Saved",
            (false, false) => "Snip taken",
        }
        .to_string();
        let detail = saved_path.as_ref().map(|path| {
            format!("{} \u{00D7} {}{}{}", job.image.width, job.image.height, crate::ui::theme::DOT, file_label(path))
        });
        match self.landing.as_mut().filter(|candidate| candidate.key == id) {
            Some(landing) => landing.update = Some((title, detail, saved_path)),
            None => self.toast.update_snip(&id, Some(title), detail, saved_path),
        }
    }

    fn history_with_image(&mut self, action: HistoryAction, id: &str, image: Arc<Image>) {
        let Some(entry) = self.context.history.get(id).cloned() else { return };
        let info = SnipInfo {
            time: entry.local(),
            width: entry.width,
            height: entry.height,
            app: entry.app.clone(),
            title: entry.title.clone(),
        };
        match action {
            HistoryAction::Copy => self.context.commands.push(Command::Copy { image, note: true }),
            HistoryAction::Edit => self.open_editor(image, info, entry.saved.as_ref().map(PathBuf::from)),
            HistoryAction::Pin => self.context.commands.push(Command::Pin { image, at: None }),
            HistoryAction::Text => self.ocr(image, Some(entry.id.clone())),
            HistoryAction::SaveAs => self.context.commands.push(Command::SaveAs { image, info }),
            _ => {}
        }
    }

    fn history_act(&mut self, id: String, action: HistoryAction) {
        let Some(entry) = self.context.history.get(&id).cloned() else { return };
        match action {
            HistoryAction::Delete => self.context.commands.push(Command::Delete(vec![id])),
            HistoryAction::ShowFile => {
                let path = entry
                    .saved
                    .as_ref()
                    .map(PathBuf::from)
                    .filter(|candidate| candidate.exists())
                    .unwrap_or_else(|| self.context.history.image_path(&entry));
                system::show_in_folder(&path);
            }
            HistoryAction::Text if entry.text.as_ref().is_some_and(|text| !text.trim().is_empty()) => {
                let text = entry.text.clone().unwrap_or_default();
                if clipboard::set_text(&text) {
                    self.note("Copied the text", &text_preview(&text));
                }
            }
            _ => {
                let key = self.next_key("load");
                let path = self.context.history.image_path(&entry);
                self.loads.insert(key.clone(), (action, id));
                self.context.worker.send(Job::Load { key, path });
            }
        }
    }

    fn run_commands(&mut self) {
        // capped against endless chains
        for _ in 0..8 {
            let commands = std::mem::take(&mut self.context.commands);
            if commands.is_empty() {
                return;
            }
            for command in commands {
                self.run_command(command);
            }
        }
    }

    fn color_picked(&mut self, color: Color) {
        let Some(owner) = self.color_for.take() else {
            let byte = |channel: f32| (channel * 255.0).round() as u8;
            let hex = color.to_hex();
            self.context.commands.push(Command::CopyText(hex.clone()));
            self.context.commands.push(Command::Notify {
                title: format!("Copied {hex}"),
                body: format!("rgb({}, {}, {})", byte(color.r), byte(color.g), byte(color.b)),
                color: Some(color),
            });
            return;
        };
        color_picker::deliver(owner, color);
        if let Some(settings_window) = self.settings.as_mut() {
            settings_window.window.dirty = true;
        }
        for editor in &mut self.editors {
            editor.window.dirty = true;
        }
    }

    fn run_command(&mut self, command: Command) {
        match command {
            Command::Run(action) => self.run_action(action),
            Command::StartSnip { mode, delay, purpose } => self.start_snip(mode, delay, purpose),
            Command::Captured(captured) => self.captured(*captured),
            Command::CopyText(text) => {
                if !clipboard::set_text(&text) {
                    self.error("Couldn't copy", "The clipboard is busy, try again");
                }
            }
            Command::PickColorFromScreen(owner) => {
                self.start_snip(None, None, Purpose::Color);
                self.color_for = Some(owner);
            }
            Command::ColorPicked(color) => self.color_picked(color),
            Command::Notify { title, body, color } => self.toast.note(&mut self.context, &title, &body, color, false),
            Command::OpenHistory => self.open_history(),
            Command::CloseHistory => self.close_history(),
            Command::OpenSettings => self.open_settings(),
            Command::CloseSettings => self.close_settings(),
            Command::OpenEditor { image, id } => self.edit_snip(image, id),
            Command::CloseEditor(hwnd) => self.close_editor(hwnd),
            Command::Pin { image, at } => match Pin::new(&mut self.context, image, at) {
                Some(pin) => self.pins.push(pin),
                None => self.error("Couldn't pin the snip", "See rustsnip.log for details"),
            },
            Command::PinMenu { hwnd, at } => {
                if let Some(pin) = self.pins.iter().find(|candidate| candidate.window.hwnd == hwnd) {
                    let entries = pin.menu_commands();
                    self.open_popup(at, None, entries);
                }
            }
            Command::PinActualSize(hwnd) => {
                if let Some(pin) = self.pins.iter_mut().find(|candidate| candidate.window.hwnd == hwnd) {
                    pin.actual_size();
                }
            }
            Command::ClosePin(hwnd) => self.close_pin(hwnd),
            Command::Ocr { image, id } => self.ocr(image, id),
            Command::SaveAs { image, info } => {
                if self.overlay.active() {
                    self.after_overlay.push(Command::SaveAs { image, info });
                    return;
                }
                self.save_as(image, info);
            }
            Command::SaveTo { image, path } => self.save_to(image, path),
            Command::Copy { image, note } => {
                let key = self.next_key(if note { "copy-note" } else { "copy" });
                self.context.worker.send(Job::Encode { key, image });
            }
            Command::OpenExternal { image } => self.open_external(image),
            Command::ShowInFolder(path) => system::show_in_folder(&path),
            Command::OpenFile(path) => system::open_path(&path),
            Command::Delete(ids) => self.delete(ids),
            Command::ClearHistory => {
                let ids: Vec<String> = self.context.history.entries.iter().map(|entry| entry.id.clone()).collect();
                self.delete(ids);
            }
            Command::History { id, action } => self.history_act(id, action),
            Command::RecordHotkey(slot) => {
                self.recording = slot;
                hook::set_recording(slot.is_some());
            }
            Command::TogglePause => self.toggle_pause(),
            Command::Quit => self.quit = true,
            Command::RemoveEverything => {
                self.remove_everything = true;
                self.quit = true;
            }
        }
    }

    fn open_history(&mut self) {
        const WIDTH: f32 = 1120.0;
        const HEIGHT: f32 = 760.0;
        match self.gallery.as_mut() {
            Some(gallery) => {
                gallery.window.show(true);
                gallery.window.dirty = true;
            }
            None => {
                self.gallery = Gallery::new(&self.context, centered_rect(WIDTH, HEIGHT));
                if let Some(gallery) = self.gallery.as_mut() {
                    gallery.render(&mut self.context);
                    gallery.window.show(true);
                }
            }
        }
    }

    fn close_history(&mut self) {
        if let Some(mut gallery) = self.gallery.take() {
            gallery.window.destroy();
        }
        // cheap to reload
        self.context.thumbnails.clear();
    }

    fn open_settings(&mut self) {
        const WIDTH: f32 = 1000.0;
        const HEIGHT: f32 = 720.0;
        match self.settings.as_mut() {
            Some(settings_window) => {
                settings_window.window.show(true);
                settings_window.window.dirty = true;
            }
            None => {
                self.settings = SettingsWindow::new(&self.context, centered_rect(WIDTH, HEIGHT));
                if let Some(settings_window) = self.settings.as_mut() {
                    settings_window.render(&mut self.context);
                    settings_window.window.show(true);
                }
            }
        }
    }

    fn close_settings(&mut self) {
        self.stop_recording();
        if let Some(mut settings_window) = self.settings.take() {
            settings_window.window.destroy();
        }
    }

    fn edit_snip(&mut self, image: Arc<Image>, id: Option<String>) {
        let entry = id.as_ref().and_then(|key| self.context.history.get(key)).cloned();
        let info = match &entry {
            Some(entry) => SnipInfo {
                time: entry.local(),
                width: entry.width,
                height: entry.height,
                app: entry.app.clone(),
                title: entry.title.clone(),
            },
            None => SnipInfo { time: LocalTime::now(), width: image.width, height: image.height, ..Default::default() },
        };
        let saved = entry.and_then(|entry| entry.saved.map(PathBuf::from));
        self.open_editor(image, info, saved);
    }

    fn close_editor(&mut self, hwnd: HWND) {
        if let Some(i) = self.editors.iter().position(|candidate| candidate.window.hwnd == hwnd) {
            let mut editor = self.editors.remove(i);
            editor.window.destroy();
        }
    }

    fn close_pin(&mut self, hwnd: HWND) {
        if let Some(pin) = self.pins.iter_mut().find(|candidate| candidate.window.hwnd == hwnd) {
            if pin.closing.is_none() {
                pin.closing = Some(Instant::now());
                pin.window.dirty = true;
            }
        }
    }

    fn save_to(&mut self, image: Arc<Image>, path: PathBuf) {
        let settings = &self.context.settings;
        let format = ImageFormat::from_path(&path);
        let key = "save".to_string();
        self.context.worker.send(Job::Save {
            key,
            image,
            path,
            format,
            quality: settings.jpeg_quality,
            level: settings.png_level,
        });
    }

    fn open_external(&mut self, image: Arc<Image>) {
        let folder = temp_folder();
        let _ = std::fs::create_dir_all(&folder);
        let path = folder.join(format!("edit {}.png", History::new_id()));
        let level = self.context.settings.png_level;
        self.context.worker.send(Job::Save {
            key: "external".into(),
            image,
            path,
            format: ImageFormat::Png,
            quality: 100,
            level,
        });
    }

    fn toggle_pause(&mut self) {
        let paused = !hook::paused();
        hook::set_paused(paused);
        self.sync_tray();
        if paused {
            self.note("Shortcuts paused", "Windows gets its own shortcuts back until you resume");
        } else {
            self.note("Shortcuts back on", "");
        }
    }

    fn save_as(&mut self, image: Arc<Image>, info: SnipInfo) {
        let settings = &self.context.settings;
        let owner = unsafe { GetForegroundWindow() };
        let ours = self.glass_windows().iter().any(|window| window.hwnd == owner)
            || self.pins.iter().any(|pin| pin.window.hwnd == owner);
        let owner = if ours { owner } else { self.context.main };
        let name = export::file_name(&settings.file_name, &info);
        let Some((path, format)) = export::save_dialog(owner, &settings.save_folder(), &name, settings.format) else {
            return;
        };
        let key = match self.toast.snip_id() {
            Some(id)
                if self
                    .context
                    .history
                    .get(id)
                    .is_some_and(|entry| entry.width == image.width && entry.height == image.height) =>
            {
                format!("save:{id}")
            }
            _ => "save".into(),
        };
        let (quality, level) = (settings.jpeg_quality, settings.png_level);
        self.context.worker.send(Job::Save { key, image, path, format, quality, level });
    }

    fn delete(&mut self, ids: Vec<String>) {
        if ids.is_empty() {
            return;
        }
        if self.toast.snip_id().is_some_and(|shown| ids.iter().any(|deleted| deleted == shown)) {
            self.toast.dismiss();
        }
        for id in &ids {
            self.context.thumbnails.remove(id);
        }
        let files = self.context.history.remove(&ids);
        self.context.worker.send(Job::Delete(files));
        if let Some(gallery) = self.gallery.as_mut() {
            gallery.window.dirty = true;
        }
    }

    fn recorded(&mut self, hotkey: Hotkey) {
        let Some(slot) = self.recording else {
            hook::set_recording(false);
            return;
        };
        let plain = !hotkey.ctrl && !hotkey.alt && !hotkey.shift && !hotkey.win;
        if plain && hotkey.virtual_key == VK_ESCAPE.0 {
            self.stop_recording();
            return;
        }
        let hotkey = if plain && (hotkey.virtual_key == VK_BACK.0 || hotkey.virtual_key == VK_DELETE.0) {
            Hotkey::NONE
        } else {
            hotkey
        };
        if hotkey.is_set() {
            for other in 0..settings_ui::HOTKEYS.len() {
                if other != slot && settings_ui::hotkey_get(&self.context.settings, other) == hotkey {
                    settings_ui::hotkey_set(&mut self.context.settings, other, Hotkey::NONE);
                    let name = settings_ui::HOTKEYS[other].0;
                    self.note(&format!("{} moved here", hotkey.label()), &format!("It was the shortcut for {name}"));
                }
            }
        }
        settings_ui::hotkey_set(&mut self.context.settings, slot, hotkey);
        self.context.settings_changed = true;
        self.stop_recording();
    }

    fn stop_recording(&mut self) {
        self.recording = None;
        hook::set_recording(false);
        if let Some(settings_window) = self.settings.as_mut() {
            settings_window.recording = None;
            settings_window.window.dirty = true;
        }
    }

    fn housekeeping(&mut self, now: Instant) {
        if self.context.settings_changed {
            self.context.settings_changed = false;
            self.apply_settings();
            self.save_at = Some(now + SETTINGS_SAVE_DELAY);
        }
        if self.save_at.is_some_and(|due| due <= now) {
            self.save_at = None;
            self.context.settings.save();
            self.settings_modified = Settings::modified();
        }
        if now.duration_since(self.settings_checked) >= SETTINGS_WATCH {
            self.settings_checked = now;
            let modified = Settings::modified();
            if modified.is_some() && modified != self.settings_modified && self.save_at.is_none() {
                self.settings_modified = modified;
                let settings = Settings::load();
                if settings != self.context.settings {
                    log("settings.toml changed on disk, reloading");
                    self.context.settings = settings;
                    self.apply_settings();
                }
            }
        }
    }

    fn apply_settings(&mut self) {
        let settings = &self.context.settings;
        hook::configure(settings);
        if !window::headless() {
            system::sync_run_at_startup(settings.run_at_startup);
        }
        let old = self.context.history.prune(settings.history_limit, settings.history_days);
        if !old.is_empty() {
            self.context.worker.send(Job::Delete(old));
        }
        let frozen = !settings.glass_live;
        if let Some(gallery) = self.gallery.as_mut() {
            gallery.window.frozen_backdrop = frozen;
        }
        if let Some(settings_window) = self.settings.as_mut() {
            settings_window.window.frozen_backdrop = frozen;
        }
        for editor in &mut self.editors {
            editor.window.frozen_backdrop = frozen;
        }
        self.sync_tray();
        self.retheme();
    }
}
