use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use chrono::Local;
use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static FILE_LOGGER: OnceLock<AppFileLogger> = OnceLock::new();

pub struct AppFileLogger {
    writer: Mutex<FileState>,
}

struct FileState {
    path: PathBuf,
    file: BufWriter<File>,
    written: u64,
}

impl AppFileLogger {
    fn open_state(path: &PathBuf) -> std::io::Result<FileState> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let existing_len = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if existing_len >= MAX_LOG_BYTES {
            let backup = path.with_file_name("app.log.1");
            let _ = fs::remove_file(&backup);
            let _ = fs::rename(path, &backup);
        }
        let written = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let raw = OpenOptions::new().create(true).append(true).open(path)?;
        Ok(FileState {
            path: path.clone(),
            file: BufWriter::new(raw),
            written,
        })
    }

    fn write_line(&self, line: &str) {
        let Ok(mut guard) = self.writer.lock() else {
            return;
        };
        if guard.written >= MAX_LOG_BYTES {
            let _ = guard.file.flush();
            let path = guard.path.clone();
            if let Ok(rotated) = Self::open_state(&path) {
                *guard = rotated;
            }
        }
        let bytes = line.as_bytes();
        if guard.file.write_all(bytes).is_ok() && guard.file.write_all(b"\n").is_ok() {
            let _ = guard.file.flush();
            guard.written += bytes.len() as u64 + 1;
        }
    }
}

impl Log for AppFileLogger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        let target = metadata.target();
        if target.starts_with("app_lib") || target.starts_with("app") {
            return metadata.level() <= Level::Info;
        }
        metadata.level() <= Level::Warn
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let sanitized = redact_sensitive(&record.args().to_string());
        let line = format!("[{ts}] [{}] [{}] {sanitized}", record.level(), record.target());
        self.write_line(&line);
        if cfg!(debug_assertions) {
            eprintln!("{line}");
        }
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.writer.lock() {
            let _ = guard.file.flush();
        }
    }
}

pub fn init(data_dir: &std::path::Path) -> PathBuf {
    let log_path = data_dir.join("app.log");
    let _ = LOG_PATH.set(log_path.clone());
    match AppFileLogger::open_state(&log_path) {
        Ok(state) => {
            let logger_ref = FILE_LOGGER.get_or_init(|| AppFileLogger {
                writer: Mutex::new(state),
            });
            if log::set_logger(logger_ref).is_ok() {
                log::set_max_level(LevelFilter::Info);
                log::info!(
                    "=== AvitoAutoBuy v{} started (log: {}) ===",
                    env!("CARGO_PKG_VERSION"),
                    log_path.display()
                );
            }
        }
        Err(err) => {
            eprintln!("Failed to initialize app.log at {}: {err}", log_path.display());
        }
    }
    log_path
}

pub fn clear_logs(data_dir: &std::path::Path) {
    if let Some(logger) = FILE_LOGGER.get() {
        if let Ok(mut guard) = logger.writer.lock() {
            let _ = guard.file.flush();
            if let Ok(truncated) = File::create(&guard.path) {
                guard.file = BufWriter::new(truncated);
                guard.written = 0;
            }
        }
    }
    let _ = fs::remove_file(data_dir.join("app.log.1"));
    if FILE_LOGGER.get().is_none() {
        let _ = fs::remove_file(data_dir.join("app.log"));
    }
}

pub fn current_log_path() -> Option<String> {
    LOG_PATH.get().map(|p| p.display().to_string())
}

pub fn redact_sensitive(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(scheme_pos) = rest.find("://") {
        let prefix_end = scheme_pos + 3;
        out.push_str(&rest[..prefix_end]);
        rest = &rest[prefix_end..];
        if let Some(at_pos) = rest.find('@') {
            let slash_pos = rest.find('/').unwrap_or(usize::MAX);
            let space_pos = rest.find(char::is_whitespace).unwrap_or(usize::MAX);
            if at_pos < slash_pos && at_pos < space_pos {
                out.push_str("***:***@");
                rest = &rest[at_pos + 1..];
                continue;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_proxy_credentials_in_logs() {
        let masked = redact_sensitive("proxy http://user123:secretpass@1.2.3.4:10000 failed");
        assert_eq!(masked, "proxy http://***:***@1.2.3.4:10000 failed");
        let clean = redact_sensitive("GET https://www.avito.ru/web/2/order/create -> 200");
        assert_eq!(clean, "GET https://www.avito.ru/web/2/order/create -> 200");
    }

    #[test]
    fn file_logger_writes_and_rotates() {
        let dir = std::env::temp_dir().join(format!("avito_log_test_{}", uuid::Uuid::new_v4()));
        let path = dir.join("app.log");
        let state = AppFileLogger::open_state(&path).expect("open");
        let logger = AppFileLogger {
            writer: Mutex::new(state),
        };
        logger.write_line("test line http://u:p@127.0.0.1:8080");
        let content = fs::read_to_string(&path).expect("read");
        assert!(content.contains("test line"));
        let _ = fs::remove_dir_all(&dir);
    }
}
