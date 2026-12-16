use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::core::{HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

const LOG_LIMIT: u64 = 1 << 20;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
pub const APP_NAME: &str = "RustSnip";
pub const BASE_DPI: f32 = 96.0;
/// filetime counts 100 ns steps from 1601
const FILETIME_STEPS_PER_MILLISECOND: i64 = 10_000;
const MILLISECONDS_FROM_1601_TO_1970: i64 = 11_644_473_600_000;
const MAX_FILE_NAME_CHARACTERS: usize = 150;

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buffer: &[u16]) -> String {
    let length = buffer.iter().position(|&unit| unit == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

pub fn app_folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        #[cfg(feature = "preview")]
        if let Some(value) = std::env::var_os("RUSTSNIP_DATA") {
            let folder = PathBuf::from(value);
            let _ = fs::create_dir_all(&folder);
            return folder;
        }
        let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let folder = base.join(APP_NAME);
        let _ = fs::create_dir_all(&folder);
        folder
    })
}

pub fn log_path() -> PathBuf {
    app_folder().join("rustsnip.log")
}

pub fn old_log_path() -> PathBuf {
    log_path().with_extension("old.log")
}

pub fn log(message: &str) {
    let path = log_path();
    if fs::metadata(&path).map(|metadata| metadata.len() > LOG_LIMIT).unwrap_or(false) {
        let _ = fs::rename(&path, old_log_path());
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let now = LocalTime::now();
        let _ = writeln!(file, "{} {}", now.timestamp(), message);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub weekday: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millisecond: u16,
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

impl LocalTime {
    fn from_system(time: &SYSTEMTIME) -> LocalTime {
        LocalTime {
            year: time.wYear,
            month: time.wMonth,
            day: time.wDay,
            weekday: time.wDayOfWeek,
            hour: time.wHour,
            minute: time.wMinute,
            second: time.wSecond,
            millisecond: time.wMilliseconds,
        }
    }

    pub fn now() -> LocalTime {
        LocalTime::from_system(&unsafe { GetLocalTime() })
    }

    pub fn from_unix_milliseconds(milliseconds: i64) -> LocalTime {
        let ticks = (milliseconds + MILLISECONDS_FROM_1601_TO_1970) * FILETIME_STEPS_PER_MILLISECOND;
        let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> u32::BITS) as u32 };
        unsafe {
            let mut utc = SYSTEMTIME::default();
            let mut local = SYSTEMTIME::default();
            if FileTimeToSystemTime(&file_time, &mut utc).is_err()
                || SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_err()
            {
                return LocalTime::default();
            }
            LocalTime::from_system(&local)
        }
    }

    pub fn timestamp(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            self.year, self.month, self.day, self.hour, self.minute, self.second, self.millisecond
        )
    }

    pub fn day_number(&self) -> i64 {
        // howard hinnants days_from_civil, years start in march
        const FEBRUARY: i64 = 2;
        const MARCH_TO_ZERO: i64 = 9;
        const MONTHS_PER_YEAR: i64 = 12;
        const YEARS_PER_ERA: i64 = 400;
        const DAYS_PER_ERA: i64 = 146_097;
        const DAYS_PER_YEAR: i64 = 365;
        const LEAP_EVERY: i64 = 4;
        const LEAP_SKIPPED_EVERY: i64 = 100;
        // (153 * month + 2) / 5 is the days before a month
        const MONTH_DAYS_SLOPE: i64 = 153;
        const MONTH_DAYS_STEP: i64 = 5;
        // from 0000-03-01 to 1970-01-01
        const DAYS_TO_1970: i64 = 719_468;
        let (year, month, day) = (self.year as i64, self.month as i64, self.day as i64);
        let march_year = if month <= FEBRUARY { year - 1 } else { year };
        let era = march_year.div_euclid(YEARS_PER_ERA);
        let year_of_era = march_year - era * YEARS_PER_ERA;
        let month_from_march = (month + MARCH_TO_ZERO) % MONTHS_PER_YEAR;
        let day_of_year = (MONTH_DAYS_SLOPE * month_from_march + 2) / MONTH_DAYS_STEP + day - 1;
        let day_of_era =
            year_of_era * DAYS_PER_YEAR + year_of_era / LEAP_EVERY - year_of_era / LEAP_SKIPPED_EVERY + day_of_year;
        era * DAYS_PER_ERA + day_of_era - DAYS_TO_1970
    }

    pub fn clock(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn month_name(&self) -> &'static str {
        MONTHS[(self.month.clamp(1, MONTHS.len() as u16) - 1) as usize]
    }

    pub fn weekday_name(&self) -> &'static str {
        WEEKDAYS[(self.weekday % WEEKDAYS.len() as u16) as usize]
    }

    pub fn day_label(&self, today: &LocalTime) -> String {
        const WEEK: i64 = WEEKDAYS.len() as i64;
        let difference = today.day_number() - self.day_number();
        match difference {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            2..WEEK => self.weekday_name().into(),
            _ if self.year == today.year => format!("{} {}", self.day, self.month_name()),
            _ => format!("{} {} {}", self.day, self.month_name(), self.year),
        }
    }
}

pub fn unix_milliseconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let raw: PWSTR = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0 as *const _));
        text.map(PathBuf::from)
    }
}

pub fn screenshots_folder() -> PathBuf {
    known_folder(&FOLDERID_Screenshots)
        .or_else(|| known_folder(&FOLDERID_Pictures).map(|pictures| pictures.join("Screenshots")))
        .unwrap_or_else(|| app_folder().join("Screenshots"))
}

pub fn open_path(path: &Path) {
    let wide_path = HSTRING::from(path.as_os_str());
    unsafe { ShellExecuteW(None, &HSTRING::from("open"), &wide_path, None, None, SW_SHOWNORMAL) };
}

pub fn open_with(app: &str, path: &Path) {
    let file = HSTRING::from(format!("\"{}\"", path.display()));
    unsafe { ShellExecuteW(None, &HSTRING::from("open"), &HSTRING::from(app), &file, None, SW_SHOWNORMAL) };
}

pub fn show_in_folder(path: &Path) {
    unsafe {
        let wide_path = HSTRING::from(path.as_os_str());
        let item = ILCreateFromPathW(&wide_path);
        if item.is_null() {
            if let Some(folder) = path.parent() {
                open_path(folder);
            }
            return;
        }
        let _ = SHOpenFolderAndSelectItems(item, None, 0);
        ILFree(Some(item));
    }
}

pub fn process_name(process_id: u32) -> String {
    const PATH_CAPACITY: usize = 512;
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) else {
            return String::new();
        };
        let mut path = [0u16; PATH_CAPACITY];
        let mut length = path.len() as u32;
        let found = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut length);
        let _ = CloseHandle(process);
        if found.is_err() {
            return String::new();
        }
        let path = String::from_utf16_lossy(&path[..length as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_string()
    }
}

fn run_key() -> Option<HKEY> {
    let mut key = HKEY::default();
    let access = KEY_SET_VALUE | KEY_QUERY_VALUE;
    let name = wide(RUN_KEY);
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(name.as_ptr()), None, access, &mut key) };
    (status == ERROR_SUCCESS).then_some(key)
}

/// a moved or deleted exe counts as no entry
pub fn sync_run_at_startup(on: bool) {
    let entry = read_string(HKEY_CURRENT_USER, RUN_KEY, APP_NAME);
    let working = entry.as_deref().is_some_and(|command| Path::new(command.trim_matches('"')).is_file());
    if on && !working {
        set_run_at_startup(true);
    } else if !on && entry.is_some() {
        set_run_at_startup(false);
    }
}

fn set_run_at_startup(on: bool) {
    let Some(key) = run_key() else { return };
    let name = wide(APP_NAME);
    unsafe {
        if on {
            let command = std::env::current_exe().map(|path| format!("\"{}\"", path.display())).unwrap_or_default();
            let value = wide(&command);
            let bytes = std::slice::from_raw_parts(value.as_ptr() as *const u8, value.len() * 2);
            let _ = RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes));
        } else {
            let _ = RegDeleteValueW(key, PCWSTR(name.as_ptr()));
        }
        let _ = RegCloseKey(key);
    }
}

pub fn read_dword(root: HKEY, path: &str, value: &str) -> Option<u32> {
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let (wide_path, wide_value) = (wide(path), wide(value));
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(wide_path.as_ptr()),
            PCWSTR(wide_value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut data as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    (status == ERROR_SUCCESS).then_some(data)
}

fn read_string(root: HKEY, path: &str, value: &str) -> Option<String> {
    let (wide_path, wide_value) = (wide(path), wide(value));
    let read = |buffer: Option<*mut std::ffi::c_void>, size: &mut u32| unsafe {
        let (path, value) = (PCWSTR(wide_path.as_ptr()), PCWSTR(wide_value.as_ptr()));
        RegGetValueW(root, path, value, RRF_RT_REG_SZ, None, buffer, Some(size as *mut u32))
    };
    let mut size = 0;
    if read(None, &mut size) != ERROR_SUCCESS {
        return None;
    }
    let mut buffer = vec![0u16; size as usize / size_of::<u16>()];
    (read(Some(buffer.as_mut_ptr().cast()), &mut size) == ERROR_SUCCESS).then(|| from_wide(&buffer))
}

pub fn human_size(bytes: u64) -> String {
    const KB: u64 = 1 << 10;
    const MB: u64 = 1 << 20;
    const GB: u64 = 1 << 30;
    match bytes {
        size if size >= GB => format!("{:.1} GB", size as f64 / GB as f64),
        size if size >= MB => format!("{:.1} MB", size as f64 / MB as f64),
        size if size >= KB => format!("{:.0} KB", size as f64 / KB as f64),
        size => format!("{size} B"),
    }
}

pub fn clean_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|character| if character.is_control() || r#"<>:"/\|?*"#.contains(character) { '_' } else { character })
        .collect();
    let trimmed = cleaned.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        "Snip".into()
    } else {
        trimmed.chars().take(MAX_FILE_NAME_CHARACTERS).collect()
    }
}
