mod auth;
mod avito_client;
mod checkout;
mod logger;
mod models;
mod proxy;
mod queue;
mod pvz;
mod scheduler;
mod storage;
use std::collections::HashMap;
use std::sync::Arc;

use tauri::{AppHandle, Manager, State};

use crate::auth::AuthManager;
use crate::avito_client::AvitoClient;
use crate::models::{
    AppBootstrapPayload, AuthStatusPayload, AvitoAddressListResponse, GeocodeResult, ItemInfo,
    ProxyMode, ProxyStats, PvzInfo, PvzMode, PvzPoint, Settings, Task,
};
use crate::proxy::ProxyManager;
use crate::pvz::PvzService;
use crate::scheduler::TaskScheduler;
use crate::storage::Storage;

pub struct AppState {
    pub storage: Arc<Storage>,
    pub proxy_manager: Arc<ProxyManager>,
    pub avito: Arc<AvitoClient>,
    pub auth: Arc<AuthManager>,
    pub scheduler: Arc<TaskScheduler>,
    pub pvz: Arc<PvzService>,
}

#[tauri::command]
async fn get_bootstrap(state: State<'_, AppState>) -> Result<AppBootstrapPayload, String> {
    let auth = state.auth.get_status().await;
    let settings = state.scheduler.get_settings().await;
    let tasks = state.scheduler.get_tasks().await;
    let proxy_stats = state.proxy_manager.stats().await;
    let authenticated = auth.user.is_some() && state.avito.has_sessid().await;

    Ok(AppBootstrapPayload {
        theme: state.storage.load_theme(),
        authenticated,
        user: auth.user.clone(),
        auth,
        settings_valid: settings.is_valid(),
        settings,
        tasks,
        proxy_stats,
        data_dir: state.storage.data_dir.display().to_string(),
        log_path: logger::current_log_path()
            .unwrap_or_else(|| state.storage.data_dir.join("app.log").display().to_string()),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        git_hash: option_env!("APP_GIT_HASH").unwrap_or("").to_string(),
    })
}

#[tauri::command]
fn set_theme(app: AppHandle, state: State<'_, AppState>, theme: models::AppTheme) -> Result<(), String> {
    state.storage.save_theme(theme)?;
    apply_window_theme(&app, theme);
    Ok(())
}

fn apply_window_theme(app: &AppHandle, theme: models::AppTheme) {
    if let Some(window) = app.get_webview_window("main") {
        let theme = match theme {
            models::AppTheme::Dark => tauri::Theme::Dark,
            models::AppTheme::Light => tauri::Theme::Light,
        };
        if let Err(err) = window.set_theme(Some(theme)) {
            log::warn!("[ui] Could not apply window theme: {err}");
        }
    }
}

#[tauri::command]
async fn get_status(state: State<'_, AppState>) -> Result<AuthStatusPayload, String> {
    Ok(state.auth.get_status().await)
}

#[tauri::command]
async fn open_avito_login(state: State<'_, AppState>) -> Result<(), String> {
    state.auth.open_login_window(Arc::clone(&state.auth))
}

#[tauri::command]
fn close_avito_login(app: AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("avito_login") {
        let _ = win.close();
    }
    Ok(())
}

#[tauri::command]
async fn logout(state: State<'_, AppState>) -> Result<(), String> {
    state.auth.logout().await;
    Ok(())
}

#[tauri::command]
async fn verify_avito_session(state: State<'_, AppState>) -> Result<AuthStatusPayload, String> {
    state.auth.verify_session().await
}

#[tauri::command]
async fn save_settings(
    state: State<'_, AppState>,
    mut settings: Settings,
) -> Result<serde_json::Value, String> {
    if settings.pvz_mode == PvzMode::Auto
        && settings.delivery_address.id.is_none()
        && settings.delivery_address.address_text.trim().is_empty()
    {
        if let Ok(addrs) = state.avito.list_addresses().await {
            if let Some(def) = addrs.list.iter().find(|a| a.is_default).or_else(|| addrs.list.first()) {
                settings.delivery_address.id = Some(def.id);
                settings.delivery_address.address_text = def.full_text.clone();
            }
        }
    }
    let saved = state.scheduler.save_settings(settings).await?;
    Ok(serde_json::json!({
        "settings": &saved,
        "isValid": saved.is_valid(),
    }))
}

#[tauri::command]
async fn check_item(state: State<'_, AppState>, url: String) -> Result<ItemInfo, String> {
    state.avito.check_item(&url).await
}

#[tauri::command]
async fn create_task(
    state: State<'_, AppState>,
    url: String,
    scheduled_at: String,
    item_info: Option<ItemInfo>,
) -> Result<Task, String> {
    state
        .scheduler
        .create_task(url, scheduled_at, item_info)
        .await
}

#[tauri::command]
async fn update_task(
    state: State<'_, AppState>,
    id: String,
    scheduled_at: Option<String>,
    url: Option<String>,
) -> Result<Task, String> {
    state.scheduler.update_task(&id, scheduled_at, url).await
}

#[tauri::command]
async fn delete_task(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.scheduler.delete_task(&id).await
}

#[tauri::command]
async fn run_task_now(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.scheduler.run_task_now(&id).await
}

#[tauri::command]
async fn reorder_task(state: State<'_, AppState>, id: String, target_id: String) -> Result<Vec<Task>, String> {
    state.scheduler.reorder_task(&id, &target_id).await
}

#[tauri::command]
async fn recheck_queue_payment(state: State<'_, AppState>, id: String) -> Result<(), String> {
    state.scheduler.recheck_queue_payment(&id).await
}

#[tauri::command]
async fn get_proxy_stats(state: State<'_, AppState>) -> Result<ProxyStats, String> {
    Ok(state.proxy_manager.stats().await)
}

#[tauri::command]
async fn refresh_proxies(state: State<'_, AppState>) -> Result<ProxyStats, String> {
    Ok(state.proxy_manager.refresh_proxies().await)
}

#[tauri::command]
async fn update_proxy_config(
    state: State<'_, AppState>,
    mode: ProxyMode,
    custom_proxies: Vec<String>,
) -> Result<ProxyStats, String> {
    Ok(state.proxy_manager.update_config(mode, custom_proxies).await)
}

#[tauri::command]
async fn fetch_pvz_points(
    state: State<'_, AppState>,
    lat: f64,
    lon: f64,
    span_lat: f64,
    span_lon: f64,
) -> Result<Vec<PvzPoint>, String> {
    state.pvz.fetch_points(lat, lon, span_lat, span_lon).await
}

#[tauri::command]
async fn fetch_pvz_info(
    state: State<'_, AppState>,
    ids: Vec<String>,
) -> Result<HashMap<String, PvzInfo>, String> {
    Ok(state.pvz.fetch_infos(ids).await)
}

#[tauri::command]
async fn geocode(state: State<'_, AppState>, q: String) -> Result<Vec<GeocodeResult>, String> {
    Ok(state.pvz.geocode(&q).await)
}

#[tauri::command]
async fn reverse_geocode(
    state: State<'_, AppState>,
    lat: f64,
    lon: f64,
) -> Result<String, String> {
    Ok(state.pvz.reverse_geocode(lat, lon).await)
}

#[tauri::command]
async fn list_avito_addresses(state: State<'_, AppState>) -> Result<AvitoAddressListResponse, String> {
    state.avito.list_addresses().await
}

#[tauri::command]
async fn set_default_avito_address(
    state: State<'_, AppState>,
    address_id: i64,
    geo_session_id: String,
) -> Result<(), String> {
    state
        .avito
        .set_default_address(address_id, &geo_session_id)
        .await
}

#[tauri::command]
async fn delete_avito_address(
    state: State<'_, AppState>,
    address_id: i64,
    geo_session_id: String,
) -> Result<(), String> {
    state
        .avito
        .delete_address(address_id, &geo_session_id)
        .await
}

#[tauri::command]
fn open_data_dir(state: State<'_, AppState>) -> Result<(), String> {
    let dir = state.storage.data_dir.clone();
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&dir)
            .spawn()
            .map_err(|e| format!("Не удалось открыть папку: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
fn open_external_url(url: String) -> Result<(), String> {
    let trimmed = url.trim();
    let parsed = url::Url::parse(trimmed).map_err(|_| "Некорректный URL".to_string())?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("Допускаются только http/https ссылки".to_string());
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", parsed.as_str()])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Не удалось открыть браузер: {e}"))?;
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = parsed;
    }
    Ok(())
}

#[tauri::command]
async fn clear_app_cache(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    state.scheduler.clear_all_tasks().await?;
    state.auth.logout().await;
    state.avito.clear_cache();
    state.pvz.clear_cache().await;
    state.proxy_manager.wipe_all().await;
    state.scheduler.reset_settings().await;

    if let Some(login_win) = app.get_webview_window("avito_login") {
        let _ = login_win.close();
    }
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.clear_all_browsing_data();
    }

    let login_profile = std::env::temp_dir().join("avito-autobuy-login-profile");
    if login_profile.exists() {
        let _ = std::fs::remove_dir_all(&login_profile);
    }

    state.storage.wipe_all();
    logger::clear_logs(&state.storage.data_dir);
    Ok(())
}

#[tauri::command]
fn restart_app(app: AppHandle) {
    app.restart();
}

#[tauri::command]
fn write_client_log(level: String, message: String) {
    match level.as_str() {
        "error" => log::error!("[ui] {message}"),
        "warn" => log::warn!("[ui] {message}"),
        _ => log::info!("[ui] {message}"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let handle = app.handle().clone();
            let storage = Arc::new(Storage::new(&handle));
            logger::init(&storage.data_dir);
            apply_window_theme(&handle, storage.load_theme());
            let proxy_manager = ProxyManager::new(handle.clone(), Arc::clone(&storage));
            let avito = AvitoClient::new(handle.clone(), Arc::clone(&proxy_manager), Arc::clone(&storage));
            let auth = AuthManager::new(handle.clone(), Arc::clone(&avito));
            let scheduler = TaskScheduler::new(
                handle.clone(),
                Arc::clone(&storage),
                Arc::clone(&avito),
                Arc::clone(&proxy_manager),
            );
            let pvz = Arc::new(PvzService::new());

            app.manage(AppState {
                storage,
                proxy_manager: Arc::clone(&proxy_manager),
                avito,
                auth: Arc::clone(&auth),
                scheduler: Arc::clone(&scheduler),
                pvz,
            });

            if let (Some(main_win), Some(icon)) = (
                app.get_webview_window("main"),
                app.default_window_icon().cloned(),
            ) {
                let _ = main_win.set_icon(icon);
            }

            tauri::async_runtime::spawn(async move {
                auth.restore_on_startup().await;
                scheduler.restore_pending_timers().await;
                if proxy_manager.needs_initial_refresh().await
                    && proxy_manager.mode().await != ProxyMode::DirectOnly
                {
                    let _ = proxy_manager.refresh_proxies().await;
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            get_status,
            open_avito_login,
            close_avito_login,
            logout,
            save_settings,
            set_theme,
            check_item,
            create_task,
            update_task,
            delete_task,
            run_task_now,
            reorder_task,
            recheck_queue_payment,
            get_proxy_stats,
            refresh_proxies,
            update_proxy_config,
            fetch_pvz_points,
            fetch_pvz_info,
            geocode,
            reverse_geocode,
            list_avito_addresses,
            set_default_avito_address,
            delete_avito_address,
            open_data_dir,
            open_external_url,
            clear_app_cache,
            restart_app,
            verify_avito_session,
            write_client_log,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
