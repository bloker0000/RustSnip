use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::image::{encode_dib, encode_png, load_png, Image};
use crate::settings::{ImageFormat, PngLevel};

pub const WM_WORKER: u32 = WM_APP + 4;
const THREADS: usize = 2;
const THUMBNAIL_WIDTH: u32 = 480;
const THUMBNAIL_HEIGHT: u32 = 300;

pub struct Finish {
    pub id: String,
    pub image: Arc<Image>,
    pub clipboard: bool,
    pub history: Option<(PathBuf, PathBuf)>,
    pub save: Option<(PathBuf, ImageFormat, u32, PngLevel)>,
}

pub enum Job {
    Finish(Finish),
    Thumbnail { key: String, path: PathBuf },
    Load { key: String, path: PathBuf },
    Ocr { key: String, image: Arc<Image>, language: String, line_breaks: bool },
    Save { key: String, image: Arc<Image>, path: PathBuf, format: ImageFormat, quality: u32, level: PngLevel },
    Encode { key: String, image: Arc<Image> },
    Delete(Vec<PathBuf>),
}

pub enum Done {
    Finished {
        id: String,
        png: Option<Vec<u8>>,
        dib: Option<Vec<u8>>,
        thumbnail: Option<Image>,
        bytes: u64,
        saved: Option<Result<PathBuf, String>>,
        history_ok: bool,
    },
    Thumbnail {
        key: String,
        image: Option<Image>,
    },
    Loaded {
        key: String,
        image: Result<Image, String>,
    },
    Ocr {
        key: String,
        text: Result<String, String>,
    },
    Saved {
        key: String,
        result: Result<PathBuf, String>,
    },
    Encoded {
        key: String,
        png: Vec<u8>,
        dib: Vec<u8>,
    },
}

pub struct Worker {
    sender: Sender<Job>,
    done: Arc<Mutex<Vec<Done>>>,
}

impl Worker {
    pub fn start(target: HWND) -> Worker {
        let (sender, receiver) = channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));
        let done = Arc::new(Mutex::new(Vec::new()));
        let target = target.0 as isize;
        for _ in 0..THREADS {
            let receiver: Arc<Mutex<Receiver<Job>>> = receiver.clone();
            let done = done.clone();
            std::thread::spawn(move || {
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                }
                loop {
                    let job = match receiver.lock().unwrap().recv() {
                        Ok(job) => job,
                        Err(_) => return,
                    };
                    if let Some(result) = run(job) {
                        done.lock().unwrap().push(result);
                        unsafe {
                            let _ = PostMessageW(Some(HWND(target as *mut _)), WM_WORKER, WPARAM(0), LPARAM(0));
                        }
                    }
                }
            });
        }
        Worker { sender, done }
    }

    pub fn send(&self, job: Job) {
        let _ = self.sender.send(job);
    }

    pub fn take(&self) -> Vec<Done> {
        std::mem::take(&mut *self.done.lock().unwrap())
    }
}

fn run(job: Job) -> Option<Done> {
    match job {
        Job::Finish(request) => Some(finish(request)),
        Job::Thumbnail { key, path } => Some(Done::Thumbnail { key, image: load_png(&path).ok() }),
        Job::Load { key, path } => Some(Done::Loaded { key, image: load_png(&path) }),
        Job::Ocr { key, image, language, line_breaks } => {
            Some(Done::Ocr { key, text: crate::ocr::recognize(&image, &language, line_breaks) })
        }
        Job::Save { key, image, path, format, quality, level } => {
            let result = crate::export::save(&image, &path, format, quality, level).map(|_| path);
            Some(Done::Saved { key, result })
        }
        Job::Encode { key, image } => {
            let png = encode_png(&image, PngLevel::Fast).unwrap_or_default();
            Some(Done::Encoded { key, png, dib: encode_dib(&image) })
        }
        Job::Delete(files) => {
            crate::history::delete_files(&files);
            None
        }
    }
}

fn finish(request: Finish) -> Done {
    let image = &request.image;
    // one png for clipboard and history
    let png = encode_png(image, PngLevel::Fast).ok();
    let dib = request.clipboard.then(|| encode_dib(image));
    let thumbnail = image.fit(THUMBNAIL_WIDTH, THUMBNAIL_HEIGHT);
    let mut history_ok = false;
    let mut bytes = 0;
    if let (Some((file, thumbnail_file)), Some(png)) = (&request.history, &png) {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        history_ok = std::fs::write(file, png).is_ok();
        bytes = png.len() as u64;
        if let Ok(encoded) = encode_png(&thumbnail, PngLevel::Balanced) {
            let _ = std::fs::write(thumbnail_file, encoded);
        }
    }
    let saved = request.save.map(|(path, format, quality, level)| {
        if format == ImageFormat::Png && level == PngLevel::Fast {
            if let Some(folder) = path.parent() {
                let _ = std::fs::create_dir_all(folder);
            }
            std::fs::write(&path, png.as_deref().unwrap_or_default()).map(|_| path).map_err(|error| error.to_string())
        } else {
            crate::export::save(image, &path, format, quality, level).map(|_| path)
        }
    });
    Done::Finished { id: request.id, png, dib, thumbnail: Some(thumbnail), bytes, saved, history_ok }
}
