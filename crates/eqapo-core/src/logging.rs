//! Rotated JSON logs for config, registry, SCM, wizard, and installer events.

use crate::json::{self, Json};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_BYTES: u64 = 5 * 1024 * 1024;
const KEEP: usize = 3;

/// Append-only JSON logger with 3 × 5 MB rotation.
pub struct JsonLogger {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl JsonLogger {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            lock: Mutex::new(()),
        }
    }

    /// Default simulator log directory under the process temp folder.
    pub fn sim_default() -> Self {
        let dir = std::env::temp_dir().join("EqApoModern").join("logs");
        Self::new(dir)
    }

    pub fn log(&self, event: &str, detail: Json) {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let _ = fs::create_dir_all(&self.dir);
        let path = self.dir.join("eqapo.jsonl");
        let _ = rotate_if_needed(&path);
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let mut rec = json::Json::obj();
        if let Some(map) = rec.as_obj_mut() {
            map.insert("ts".into(), json::n(ts as f64));
            map.insert("event".into(), json::s(event));
            map.insert("detail".into(), detail);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "{}", rec.stringify());
        }
    }
}

fn rotate_if_needed(path: &Path) -> std::io::Result<()> {
    let len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if len < MAX_BYTES {
        return Ok(());
    }
    for i in (1..KEEP).rev() {
        let from = rotated(path, i);
        let to = rotated(path, i + 1);
        if from.exists() {
            let _ = replace_log(&from, &to);
        }
    }
    let _ = replace_log(path, &rotated(path, 1));
    let oldest = rotated(path, KEEP);
    if oldest.exists() {
        let _ = fs::remove_file(oldest);
    }
    Ok(())
}

fn rotated(path: &Path, n: usize) -> PathBuf {
    PathBuf::from(format!("{}.{}", path.display(), n))
}

fn replace_log(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        fs::remove_file(to)?;
    }
    fs::rename(from, to)
}
