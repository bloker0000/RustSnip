use std::io::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::system::{app_folder, log, unix_milliseconds, LocalTime};

const MILLISECONDS_PER_DAY: i64 = 86_400_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub time: i64,
    // short keys for older histories
    #[serde(rename = "w")]
    pub width: u32,
    #[serde(rename = "h")]
    pub height: u32,
    #[serde(default)]
    pub app: String,
    #[serde(default)]
    pub title: String,
    pub file: String,
    #[serde(rename = "thumb")]
    pub thumbnail: String,
    #[serde(default)]
    pub saved: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub mode: String,
}

impl Entry {
    pub fn local(&self) -> LocalTime {
        LocalTime::from_unix_milliseconds(self.time)
    }

    pub fn matches(&self, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let time = self.local();
        let searchable = format!(
            "{} {} {} {}x{} {} {} {} {}",
            self.app,
            self.title,
            self.text.as_deref().unwrap_or(""),
            self.width,
            self.height,
            time.weekday_name(),
            time.month_name(),
            time.day,
            self.saved.as_deref().unwrap_or("")
        )
        .to_lowercase();
        query.to_lowercase().split_whitespace().all(|word| searchable.contains(word))
    }
}

pub struct History {
    pub folder: PathBuf,
    /// newest first
    pub entries: Vec<Entry>,
    pub revision: u64,
}

impl History {
    pub fn load() -> History {
        let folder = app_folder().join("history");
        let _ = std::fs::create_dir_all(&folder);
        let mut entries: Vec<Entry> = std::fs::read_to_string(folder.join("index.jsonl"))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.time));
        History { folder, entries, revision: 1 }
    }

    pub fn new_id() -> String {
        let now = LocalTime::now();
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
            now.year, now.month, now.day, now.hour, now.minute, now.second, now.millisecond
        )
    }

    pub fn files_for(id: &str) -> (String, String) {
        let month = id.get(..6).unwrap_or("misc");
        (format!("{month}/{id}.png"), format!("{month}/{id}.thumb.png"))
    }

    pub fn path(&self, relative_path: &str) -> PathBuf {
        self.folder.join(relative_path)
    }

    pub fn image_path(&self, entry: &Entry) -> PathBuf {
        self.path(&entry.file)
    }

    pub fn thumbnail_path(&self, entry: &Entry) -> PathBuf {
        self.path(&entry.thumbnail)
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.revision += 1;
        self.entries.iter_mut().find(|entry| entry.id == id)
    }

    pub fn add(&mut self, entry: Entry) {
        if let Ok(mut file) =
            std::fs::OpenOptions::new().create(true).append(true).open(self.folder.join("index.jsonl"))
        {
            if let Ok(line) = serde_json::to_string(&entry) {
                let _ = writeln!(file, "{line}");
            }
        }
        self.entries.insert(0, entry);
        self.revision += 1;
    }

    pub fn write_index(&self) {
        let mut text = String::new();
        for entry in self.entries.iter().rev() {
            if let Ok(line) = serde_json::to_string(entry) {
                text.push_str(&line);
                text.push('\n');
            }
        }
        let staged = self.folder.join("index.tmp");
        if std::fs::write(&staged, text).is_ok() {
            let _ = std::fs::rename(&staged, self.folder.join("index.jsonl"));
        }
    }

    pub fn remove(&mut self, ids: &[String]) -> Vec<PathBuf> {
        let mut files = Vec::new();
        self.entries.retain(|entry| {
            if ids.contains(&entry.id) {
                files.push(self.folder.join(&entry.file));
                files.push(self.folder.join(&entry.thumbnail));
                false
            } else {
                true
            }
        });
        self.write_index();
        self.revision += 1;
        files
    }

    /// 0 means no limit
    pub fn prune(&mut self, limit: u32, days: u32) -> Vec<PathBuf> {
        let cutoff = if days > 0 { unix_milliseconds() - days as i64 * MILLISECONDS_PER_DAY } else { i64::MIN };
        let doomed: Vec<String> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(i, entry)| (limit > 0 && *i >= limit as usize) || entry.time < cutoff)
            .map(|(_, entry)| entry.id.clone())
            .collect();
        if doomed.is_empty() {
            return Vec::new();
        }
        log(&format!("history: removing {} old snips", doomed.len()));
        self.remove(&doomed)
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|entry| entry.bytes).sum()
    }
}

pub fn delete_files(files: &[PathBuf]) {
    for file in files {
        let _ = std::fs::remove_file(file);
        if let Some(folder) = file.parent() {
            let _ = std::fs::remove_dir(folder);
        }
    }
}
