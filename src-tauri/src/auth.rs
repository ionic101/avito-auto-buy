use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::RwLock;

use crate::avito_client::{AvitoClient, SESSION_EXPIRED_MSG};
use crate::models::{AuthStatusPayload, StoredCookie};

pub struct AuthManager {
    app: AppHandle,
    avito: Arc<AvitoClient>,
    status: RwLock<AuthStatusPayload>,
}

impl AuthManager {
    pub fn new(app: AppHandle, avito: Arc<AvitoClient>) -> Arc<Self> {
        Arc::new(Self {
            app,
            avito,
            status: RwLock::new(AuthStatusPayload {
                state: "idle".to_string(),
                message: String::new(),
                user: None,
                expired: false,
            }),
        })
    }

    pub async fn get_status(&self) -> AuthStatusPayload {
        self.status.read().await.clone()
    }

    pub async fn restore_on_startup(&self) -> AuthStatusPayload {
        if !self.avito.has_sessid().await && !self.avito.has_rt().await {
            let st = AuthStatusPayload {
                state: "idle".to_string(),
                message: String::new(),
                user: None,
                expired: false,
            };
            *self.status.write().await = st.clone();
            return st;
        }

        if !self.avito.has_sessid().await && self.avito.has_rt().await {
            if let Ok(false) = self.avito.verify_session().await {
                self.avito.expire_and_notify().await;
                let st = AuthStatusPayload {
                    state: "idle".to_string(),
                    message: SESSION_EXPIRED_MSG.to_string(),
                    user: None,
                    expired: true,
                };
                *self.status.write().await = st.clone();
                return st;
            }
        }

        match self.avito.fetch_account_profile().await {
            Ok(Some(user)) => {
                let st = AuthStatusPayload {
                    state: "success".to_string(),
                    message: "Сессия восстановлена".to_string(),
                    user: Some(user),
                    expired: false,
                };
                *self.status.write().await = st.clone();
                let _ = self.app.emit("auth-state-changed", &st);
                st
            }
            Ok(None) => {
                self.avito.expire_and_notify().await;
                let st = AuthStatusPayload {
                    state: "idle".to_string(),
                    message: SESSION_EXPIRED_MSG.to_string(),
                    user: None,
                    expired: true,
                };
                *self.status.write().await = st.clone();
                st
            }
            Err(err) => {
                let cached_user = self.avito.get_session().await.and_then(|s| s.user);
                log::warn!("[auth] startup profile check failed ({err}); using cached session");
                let st = if cached_user.is_some() {
                    AuthStatusPayload {
                        state: "success".to_string(),
                        message: "Сессия загружена (офлайн)".to_string(),
                        user: cached_user,
                        expired: false,
                    }
                } else {
                    AuthStatusPayload {
                        state: "idle".to_string(),
                        message: String::new(),
                        user: None,
                        expired: false,
                    }
                };
                *self.status.write().await = st.clone();
                st
            }
        }
    }

    pub async fn verify_session(&self) -> Result<AuthStatusPayload, String> {
        let had_user = self.status.read().await.user.is_some()
            || self.avito.has_sessid().await
            || self.avito.has_rt().await;
        if !had_user {
            return Ok(AuthStatusPayload {
                state: "idle".to_string(),
                message: "Для планирования покупки войдите в аккаунт Авито".to_string(),
                user: None,
                expired: false,
            });
        }

        match self.avito.verify_session().await? {
            true => {
                let mut st = self.status.read().await.clone();
                st.state = "success".to_string();
                st.expired = false;
                Ok(st)
            }
            false => {
                self.avito.expire_and_notify().await;
                let st = AuthStatusPayload {
                    state: "idle".to_string(),
                    message: SESSION_EXPIRED_MSG.to_string(),
                    user: None,
                    expired: true,
                };
                *self.status.write().await = st.clone();
                Ok(st)
            }
        }
    }

    pub async fn import_cookies(&self, raw_cookies: Vec<StoredCookie>) -> Result<AuthStatusPayload, String> {
        let avito_cookies: Vec<StoredCookie> = raw_cookies
            .into_iter()
            .filter(|c| c.domain.contains("avito.ru") && !c.name.trim().is_empty())
            .collect();

        if !avito_cookies
            .iter()
            .any(|c| c.name == "sessid" && !c.value.is_empty())
        {
            return Err("Кука sessid не найдена".to_string());
        }

        self.avito.set_session(avito_cookies, None).await?;

        match self.avito.fetch_account_profile().await? {
            Some(user) => {
                let st = AuthStatusPayload {
                    state: "success".to_string(),
                    message: format!("Выполнен вход как {}", user.name),
                    user: Some(user),
                    expired: false,
                };
                let _ = self.app.emit("auth-state-changed", &st);
                Ok(st)
            }
            None => {
                self.avito.clear_session().await;
                Err("Куки ещё не авторизованы сервером Авито".to_string())
            }
        }
    }

    pub async fn logout(&self) {
        self.avito.clear_session().await;
        let profile_dir = std::env::temp_dir().join("avito-autobuy-login-profile");
        let _ = std::fs::remove_dir_all(&profile_dir);
        let st = AuthStatusPayload {
            state: "idle".to_string(),
            message: String::new(),
            user: None,
            expired: false,
        };
        *self.status.write().await = st.clone();
        let _ = self.app.emit("auth-state-changed", &st);
    }

    /// Opens the embedded Avito login WebView2 window and captures httpOnly `sessid`.
    /// Must run from an async command (off the main thread) to prevent Windows WebView2 deadlocks.
    pub fn open_login_window(&self, auth_arc: Arc<AuthManager>) -> Result<(), String> {
        if let Some(win) = self.app.get_webview_window("avito_login") {
            let _ = win.show();
            let _ = win.set_focus();
            return Ok(());
        }

        let url: tauri::Url = "https://www.avito.ru/#login?authsrc=h"
            .parse()
            .map_err(|e: url::ParseError| e.to_string())?;

        let profile = std::env::temp_dir().join("avito-autobuy-login-profile");

        let mut builder = WebviewWindowBuilder::new(&self.app, "avito_login", WebviewUrl::External(url))
            .title("Вход в аккаунт Авито — AvitoAutoBuy")
            .inner_size(1000.0, 800.0)
            .min_inner_size(700.0, 600.0)
            .resizable(true)
            .center()
            .data_directory(profile);
        if let Some(icon) = self.app.default_window_icon().cloned() {
            builder = builder.icon(icon).map_err(|e| e.to_string())?;
        }
        let win = builder.build().map_err(|e| e.to_string())?;
        let _ = win.show();
        let _ = win.set_focus();

        let close_handle = self.app.clone();
        win.on_window_event(move |event| {
            if let tauri::WindowEvent::Destroyed = event {
                let _ = close_handle.emit("avito-login-closed", ());
            }
        });

        let _ = self.app.emit("avito-login-opened", ());

        let handle = self.app.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10 * 60);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(800));

                let Some(win) = handle.get_webview_window("avito_login") else {
                    return;
                };

                let Ok(cookies) = win.cookies() else {
                    continue;
                };

                let has_sessid = cookies
                    .iter()
                    .any(|c| c.name() == "sessid" && !c.value().is_empty());
                if !has_sessid {
                    continue;
                }

                let mapped: Vec<StoredCookie> = cookies
                    .iter()
                    .filter(|c| c.domain().unwrap_or(".avito.ru").contains("avito.ru"))
                    .map(|c| StoredCookie {
                        name: c.name().to_string(),
                        value: c.value().to_string(),
                        domain: c.domain().unwrap_or(".avito.ru").to_string(),
                        path: c.path().unwrap_or("/").to_string(),
                        secure: c.secure().unwrap_or(true),
                        http_only: c.http_only().unwrap_or(false),
                    })
                    .collect();

                match tauri::async_runtime::block_on(auth_arc.import_cookies(mapped)) {
                    Ok(_) => {
                        log::info!("[auth] login captured and verified");
                        let _ = win.close();
                        return;
                    }
                    Err(err) => {
                        log::info!("[auth] sessid seen but not yet valid: {err}");
                        std::thread::sleep(Duration::from_secs(2));
                    }
                }
            }
        });

        Ok(())
    }
}
