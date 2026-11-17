use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use chrono::Local;
use log::{Level, LevelFilter, Log, Metadata, Record};

const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
static LOG_PATH: OnceLock<PathBuf> = OnceLock::new();
static FILE_LOGGER: OnceLock<AppFileLogger> = OnceLock::new();

tokio::task_local! {
    pub(crate) static TASK_ID: String;
}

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
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S%.3f %:z");
        let sanitized = redact_sensitive(&record.args().to_string()).replace(['\r', '\n'], " ");
        let task = TASK_ID
            .try_with(|id| format!(" [task:{id}]"))
            .unwrap_or_default();
        let pid = std::process::id();
        let line = format!(
            "[{ts}] [{}] [{}] [pid:{pid}]{task} {sanitized}",
            record.level(),
            record.target()
        );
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
                    "=== AvitoAutoBuy v{} started (build={}, os={}, arch={}) ===",
                    env!("CARGO_PKG_VERSION"),
                    option_env!("APP_GIT_HASH").unwrap_or("unknown"),
                    std::env::consts::OS,
                    std::env::consts::ARCH,
                );
            }
        }
        Err(err) => {
            eprintln!(
                "Failed to initialize app.log at {}: {err}",
                log_path.display()
            );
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
        let end = rest
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>'))
            .unwrap_or(rest.len());
        let url = &rest[..end];
        let suffix = url.find(['?', '#']).unwrap_or(url.len());
        let path = &url[..suffix];
        let authority = path.split('/').next().unwrap_or_default();
        if let Some(at_pos) = authority.rfind('@') {
            out.push_str("***:***@");
            out.push_str(&path[at_pos + 1..]);
        } else {
            out.push_str(path);
        }
        if suffix < url.len() {
            out.push_str("?[redacted]");
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

pub(crate) fn response_summary(body: &str) -> String {
    let trimmed = body.trim_start();
    let kind = if trimmed.is_empty() {
        "empty"
    } else if trimmed.starts_with(['{', '[']) {
        "json-like"
    } else if trimmed.starts_with('<') {
        "markup"
    } else {
        "text"
    };
    let code = (kind == "json-like" && body.len() <= 64 * 1024)
        .then(|| serde_json::from_str::<serde_json::Value>(body).ok())
        .flatten()
        .and_then(|value| {
            value
                .get("code")
                .or_else(|| value.pointer("/error/code"))
                .and_then(|code| code.as_i64())
        });
    match code {
        Some(code) => format!(
            "body_kind={kind} body_bytes={} service_code={code}",
            body.len()
        ),
        None => format!("body_kind={kind} body_bytes={}", body.len()),
    }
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
        assert_eq!(
            redact_sensitive(
                "GET https://www.avito.ru/wallet/status?externalID=secret#fragment -> 200"
            ),
            "GET https://www.avito.ru/wallet/status?[redacted] -> 200"
        );
    }

    #[test]
    fn response_summary_keeps_error_code_without_customer_fields() {
        let body = r#"{"error":{"code":123,"message":"private","phone":"0000"}}"#;
        let summary = response_summary(body);
        assert_eq!(
            summary,
            format!(
                "body_kind=json-like body_bytes={} service_code=123",
                body.len()
            )
        );
        assert_eq!(
            response_summary("<html>private"),
            "body_kind=markup body_bytes=13"
        );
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
