use std::fs;
use std::path::{Path, PathBuf};

use serde::{de::DeserializeOwned, Serialize};
use tauri::{AppHandle, Manager};

use crate::models::{PersistedProxyState, SessionData, Settings, Task};

pub struct Storage {
    pub data_dir: PathBuf,
}

impl Storage {
    pub fn resolve_data_dir(app: &AppHandle) -> PathBuf {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            let dir = PathBuf::from(appdata).join("AvitoAutoBuy");
            if fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
        if let Ok(app_dir) = app.path().app_data_dir() {
            let _ = fs::create_dir_all(&app_dir);
            return app_dir;
        }
        let fallback = PathBuf::from("AvitoAutoBuyData");
        let _ = fs::create_dir_all(&fallback);
        fallback
    }

    pub fn new(app: &AppHandle) -> Self {
        let data_dir = Self::resolve_data_dir(app);
        let storage = Self { data_dir };
        storage.migrate_legacy_files();
        storage
    }

    fn migrate_legacy_files(&self) {
        let mut legacy_dirs: Vec<PathBuf> = Vec::new();
        if let Ok(exe) = std::env::current_exe() {
            if let Some(parent) = exe.parent() {
                legacy_dirs.push(parent.to_path_buf());
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            legacy_dirs.push(cwd.join("dist-tauri"));
            legacy_dirs.push(cwd);
        }

        for file_name in ["tasks.json", "settings.json", "avito_session.json"] {
            let target = self.data_dir.join(file_name);
            if target.exists() {
                continue;
            }
            for dir in &legacy_dirs {
                let candidate = dir.join(file_name);
                if candidate.is_file() {
                    if let Err(err) = fs::copy(&candidate, &target) {
                        log::warn!("[storage] failed copying legacy {}: {}", candidate.display(), err);
                    } else {
                        log::info!("[storage] migrated {} -> {}", candidate.display(), target.display());
                        break;
                    }
                }
            }
        }
    }

    pub fn tasks_path(&self) -> PathBuf {
        self.data_dir.join("tasks.json")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }

    pub fn session_path(&self) -> PathBuf {
        self.data_dir.join("avito_session.json")
    }

    pub fn proxy_state_path(&self) -> PathBuf {
        self.data_dir.join("proxy_state.json")
    }

    fn load_json<T: DeserializeOwned>(&self, path: &Path) -> Option<T> {
        let content = fs::read_to_string(path).ok()?;
        match serde_json::from_str::<T>(&content) {
            Ok(parsed) => Some(parsed),
            Err(err) => {
                log::warn!("[storage] invalid JSON in {}: {}", path.display(), err);
                None
            }
        }
    }

    fn save_json<T: Serialize>(&self, path: &Path, data: &T) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("Failed to create dir: {e}"))?;
        }
        let body = serde_json::to_string_pretty(data).map_err(|e| format!("Serialize error: {e}"))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, body).map_err(|e| format!("Write temp error: {e}"))?;
        fs::rename(&tmp, path).map_err(|e| format!("Rename error: {e}"))?;
        Ok(())
    }

    pub fn load_tasks(&self) -> Vec<Task> {
        self.load_json(&self.tasks_path()).unwrap_or_default()
    }

    pub fn save_tasks(&self, tasks: &[Task]) -> Result<(), String> {
        self.save_json(&self.tasks_path(), &tasks)
    }

    pub fn load_settings(&self) -> Settings {
        self.load_json(&self.settings_path()).unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<(), String> {
        self.save_json(&self.settings_path(), settings)
    }

    pub fn load_session(&self) -> Option<SessionData> {
        let mut session: SessionData = self.load_json(&self.session_path())?;
        session.cookies.retain(|c| c.domain.contains("avito.ru") && !c.name.trim().is_empty());
        if session.cookies.iter().any(|c| c.name == "sessid" && !c.value.is_empty()) {
            Some(session)
        } else {
            None
        }
    }

    pub fn save_session(&self, session: &SessionData) -> Result<(), String> {
        self.save_json(&self.session_path(), session)
    }

    pub fn clear_session(&self) {
        let _ = fs::remove_file(self.session_path());
    }

    pub fn wipe_all(&self) {
        for path in [
            self.tasks_path(),
            self.settings_path(),
            self.session_path(),
            self.proxy_state_path(),
            self.data_dir.join("app.log.1"),
        ] {
            let _ = fs::remove_file(path);
        }
        if let Ok(entries) = fs::read_dir(&self.data_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".tmp"))
                {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }

    pub fn load_proxy_state(&self) -> PersistedProxyState {
        self.load_json(&self.proxy_state_path()).unwrap_or_default()
    }

    pub fn save_proxy_state(&self, state: &PersistedProxyState) -> Result<(), String> {
        self.save_json(&self.proxy_state_path(), state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wipe_all_removes_tasks_settings_session_proxies_logs_and_tmp() {
        let dir = std::env::temp_dir().join(format!(
            "avito_autobuy_wipe_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let storage = Storage { data_dir: dir.clone() };

        for name in [
            "tasks.json",
            "settings.json",
            "avito_session.json",
            "proxy_state.json",
            "app.log.1",
            "tasks.json.tmp",
        ] {
            fs::write(dir.join(name), "x").unwrap();
        }

        storage.wipe_all();

        for name in [
            "tasks.json",
            "settings.json",
            "avito_session.json",
            "proxy_state.json",
            "app.log.1",
            "tasks.json.tmp",
        ] {
            assert!(!dir.join(name).exists(), "{name} should be removed");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
