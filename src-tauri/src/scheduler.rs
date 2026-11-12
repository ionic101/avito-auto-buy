use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone, Utc};
use tauri::{AppHandle, Emitter};
use tokio::sync::{Mutex, RwLock};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::avito_client::AvitoClient;
use crate::checkout::execute_purchase;
use crate::models::{ItemInfo, Settings, Task};
use crate::proxy::ProxyManager;
use crate::storage::Storage;

pub struct TaskScheduler {
    app: AppHandle,
    storage: Arc<Storage>,
    avito: Arc<AvitoClient>,
    proxy_manager: Arc<ProxyManager>,
    tasks: RwLock<Vec<Task>>,
    settings: RwLock<Settings>,
    timers: Mutex<HashMap<String, JoinHandle<()>>>,
}

impl TaskScheduler {
    pub fn new(
        app: AppHandle,
        storage: Arc<Storage>,
        avito: Arc<AvitoClient>,
        proxy_manager: Arc<ProxyManager>,
    ) -> Arc<Self> {
        let mut tasks = storage.load_tasks();
        let settings = storage.load_settings();

        // Any task stuck in "running" when app terminated is marked error cleanly
        let mut changed = false;
        for t in &mut tasks {
            if t.status == "running" {
                t.status = "error".to_string();
                t.error_message = Some("Приложение было закрыто во время выполнения".to_string());
                t.logs.push(format_log(
                    "[Восстановление] Прервано перезапуском приложения",
                ));
                changed = true;
            }
        }
        if changed {
            let _ = storage.save_tasks(&tasks);
        }

        Arc::new(Self {
            app,
            storage,
            avito,
            proxy_manager,
            tasks: RwLock::new(tasks),
            settings: RwLock::new(settings),
            timers: Mutex::new(HashMap::new()),
        })
    }

    pub async fn restore_pending_timers(self: &Arc<Self>) {
        let pending: Vec<Task> = {
            let guard = self.tasks.read().await;
            guard
                .iter()
                .filter(|t| t.status == "pending")
                .cloned()
                .collect()
        };

        for task in pending {
            if let Some(target_utc) = parse_schedule_time(&task.scheduled_at) {
                let now = Utc::now();
                if target_utc < now - chrono::Duration::seconds(60) {
                    self.mark_task_error(
                        &task.id,
                        "Запланированное время прошло, пока приложение было закрыто",
                    )
                    .await;
                    continue;
                }
            }
            self.arm_timer(&task.id, &task.scheduled_at).await;
        }
    }

    pub async fn get_tasks(&self) -> Vec<Task> {
        self.tasks.read().await.clone()
    }

    pub async fn get_settings(&self) -> Settings {
        self.settings.read().await.clone()
    }

    pub async fn save_settings(&self, new_settings: Settings) -> Result<Settings, String> {
        self.storage.save_settings(&new_settings)?;
        *self.settings.write().await = new_settings.clone();
        let _ = self.app.emit(
            "settings-updated",
            serde_json::json!({
                "settings": &new_settings,
                "isValid": new_settings.is_valid(),
            }),
        );
        Ok(new_settings)
    }

    pub async fn reset_settings(&self) {
        let defaults = Settings::default();
        *self.settings.write().await = defaults.clone();
        let _ = std::fs::remove_file(self.storage.settings_path());
        let _ = self.app.emit(
            "settings-updated",
            serde_json::json!({
                "settings": defaults,
                "settingsValid": false
            }),
        );
    }

    pub async fn create_task(
        self: &Arc<Self>,
        url: String,
        scheduled_at: String,
        item_info: Option<ItemInfo>,
    ) -> Result<Task, String> {
        if !self.avito.has_sessid().await {
            return Err("Аккаунт Авито не авторизован. Нажмите «Войти в Авито» в шапке.".to_string());
        }
        let settings = self.settings.read().await.clone();
        if !settings.is_valid() {
            return Err("Перед планированием необходимо заполнить настройки пользователя".to_string());
        }

        let info = match item_info {
            Some(i) => i,
            None => self.avito.check_item(&url).await?,
        };
        if !info.is_delivery_supported {
            return Err("Данный товар не поддерживает Авито доставку".to_string());
        }

        let normalized_iso = normalize_schedule_iso(&scheduled_at)
            .ok_or_else(|| "Некорректный формат даты и времени запуска".to_string())?;

        let mut initial_logs = vec![format_log(&format!(
            "Задача создана. Запуск запланирован на {}",
            format_local_time(&normalized_iso)
        ))];
        if info.no_stock {
            initial_logs.push(format_log(
                "[Внимание] На момент добавления товара нет в наличии — при старте будет выполнен дожим доставки до 10 сек.",
            ));
        }

        let task = Task {
            id: Uuid::new_v4().to_string(),
            url: info.url,
            title: info.title,
            price_text: info.price_text,
            price_num: info.price_num,
            image: info.image,
            params: info.params,
            scheduled_at: normalized_iso,
            status: "pending".to_string(),
            error_message: None,
            order_number: None,
            payment_amount: None,
            qr_code: None,
            logs: initial_logs,
            created_at: Utc::now().to_rfc3339(),
        };

        {
            let mut guard = self.tasks.write().await;
            guard.insert(0, task.clone());
            self.storage.save_tasks(&guard)?;
        }

        let _ = self
            .app
            .emit("task-added", serde_json::json!({ "task": &task }));

        self.arm_timer(&task.id, &task.scheduled_at).await;
        Ok(task)
    }

    pub async fn update_task(
        self: &Arc<Self>,
        task_id: &str,
        scheduled_at: Option<String>,
        url: Option<String>,
    ) -> Result<Task, String> {
        let validated_url = if let Some(new_url) = url {
            let trimmed = new_url.trim();
            if trimmed.is_empty() {
                return Err("Ссылка на товар не может быть пустой".to_string());
            }
            if !trimmed.contains("avito.ru")
                || crate::avito_client::extract_item_id(trimmed).is_none()
            {
                return Err("Введите корректную ссылку на объявление Авито".to_string());
            }
            Some(trimmed.to_string())
        } else {
            None
        };

        let validated_iso = if let Some(new_time) = scheduled_at {
            let trimmed = new_time.trim();
            if trimmed.is_empty() {
                return Err("Укажите дату и время запуска".to_string());
            }
            let iso = normalize_schedule_iso(trimmed)
                .ok_or_else(|| "Некорректный формат даты и времени запуска".to_string())?;
            Some(iso)
        } else {
            None
        };

        let updated = {
            let mut guard = self.tasks.write().await;
            let task = guard
                .iter_mut()
                .find(|t| t.id == task_id)
                .ok_or_else(|| "Задача не найдена".to_string())?;

            if task.status == "running" {
                return Err("Нельзя редактировать задачу во время выполнения".to_string());
            }
            if task.status == "paid" || task.status == "awaiting_payment" {
                return Err("Заказ по этой задаче уже оформлен — создайте новую задачу".to_string());
            }
            if let Some(new_url) = validated_url {
                if new_url != task.url {
                    task.url = new_url;
                    task.logs.push(format_log("[Обновлено] Ссылка на объявление изменена"));
                }
            }
            if let Some(iso) = validated_iso {
                task.scheduled_at = iso;
            }
            if task.status == "error" || task.status == "pending" {
                task.status = "pending".to_string();
                task.error_message = None;
                task.logs.push(format_log(&format!(
                    "[Обновлено] Новое время запуска: {}",
                    format_local_time(&task.scheduled_at)
                )));
            }
            let cloned = task.clone();
            self.storage.save_tasks(&guard)?;
            cloned
        };

        let _ = self
            .app
            .emit("task-updated", serde_json::json!({ "task": &updated }));

        if updated.status == "pending" {
            self.arm_timer(&updated.id, &updated.scheduled_at).await;
        }
        Ok(updated)
    }

    pub async fn delete_task(&self, task_id: &str) -> Result<(), String> {
        self.cancel_timer(task_id).await;
        {
            let mut guard = self.tasks.write().await;
            guard.retain(|t| t.id != task_id);
            self.storage.save_tasks(&guard)?;
        }
        let _ = self
            .app
            .emit("task-deleted", serde_json::json!({ "taskId": task_id }));
        Ok(())
    }

    pub async fn clear_all_tasks(&self) {
        let handles: Vec<tokio::task::JoinHandle<()>> = {
            let mut timers = self.timers.lock().await;
            timers.drain().map(|(_, h)| h).collect()
        };
        for handle in handles {
            handle.abort();
        }
        let removed_ids: Vec<String> = {
            let mut guard = self.tasks.write().await;
            let ids = guard.iter().map(|t| t.id.clone()).collect();
            guard.clear();
            ids
        };
        let _ = std::fs::remove_file(self.storage.tasks_path());
        for id in removed_ids {
            let _ = self
                .app
                .emit("task-deleted", serde_json::json!({ "taskId": id }));
        }
    }

    pub async fn run_task_now(self: &Arc<Self>, task_id: &str) -> Result<(), String> {
        if !self.avito.has_sessid().await {
            return Err("Аккаунт Авито не авторизован. Нажмите «Войти в Авито» в шапке.".to_string());
        }
        self.cancel_timer(task_id).await;
        {
            let guard = self.tasks.read().await;
            let task = guard
                .iter()
                .find(|t| t.id == task_id)
                .ok_or_else(|| "Задача не найдена".to_string())?;
            if task.status == "running" {
                return Err("Задача уже выполняется".to_string());
            }
            if task.status == "paid" {
                return Err("Заказ по этой задаче уже оплачен".to_string());
            }
        }
        let this = Arc::clone(self);
        let id = task_id.to_string();
        tokio::spawn(async move {
            this.execute_task_id(&id).await;
        });
        Ok(())
    }

    async fn cancel_timer(&self, task_id: &str) {
        let mut guard = self.timers.lock().await;
        if let Some(handle) = guard.remove(task_id) {
            handle.abort();
        }
    }

    async fn arm_timer(self: &Arc<Self>, task_id: &str, scheduled_at: &str) {
        self.cancel_timer(task_id).await;
        let Some(target_utc) = parse_schedule_time(scheduled_at) else {
            log::warn!("[scheduler] failed parsing scheduled_at '{scheduled_at}'");
            return;
        };

        let this = Arc::clone(self);
        let id = task_id.to_string();
        let handle = tokio::spawn(async move {
            let diff_ms = (target_utc - Utc::now()).num_milliseconds();
            const TWELVE_MIN_MS: i64 = 12 * 60 * 1000;

            if diff_ms > TWELVE_MIN_MS {
                sleep_until_utc(target_utc - chrono::Duration::minutes(12)).await;
                if this.proxy_manager.needs_initial_refresh().await
                    && this.proxy_manager.mode().await != crate::models::ProxyMode::DirectOnly
                {
                    this.append_log(&id, "[Подготовка T-12м] Проверка и обновление пула прокси...")
                        .await;
                    let pm = Arc::clone(&this.proxy_manager);
                    tokio::spawn(async move {
                        let _ = pm.refresh_proxies().await;
                    });
                }
            } else if diff_ms > 20_000
                && this.proxy_manager.needs_initial_refresh().await
                && this.proxy_manager.mode().await != crate::models::ProxyMode::DirectOnly
            {
                this.append_log(&id, "[Подготовка] Обновление пула прокси перед запуском...")
                    .await;
                let pm = Arc::clone(&this.proxy_manager);
                tokio::spawn(async move {
                    let _ = pm.refresh_proxies().await;
                });
            }

            let rem_before_prewarm = (target_utc - Utc::now()).num_milliseconds();
            if rem_before_prewarm > 10_000 {
                sleep_until_utc(target_utc - chrono::Duration::seconds(8)).await;
                this.append_log(
                    &id,
                    "[Подготовка T-8с] Прогрев TLS-соединения и обновление сессии Авито...",
                )
                .await;
                let budget_ms = (target_utc - Utc::now())
                    .num_milliseconds()
                    .saturating_sub(1_000)
                    .clamp(1_000, 6_500) as u64;
                match tokio::time::timeout(
                    Duration::from_millis(budget_ms),
                    this.avito.prewarm_session(),
                )
                .await
                {
                    Ok(Ok(())) => {
                        this.append_log(&id, "[Подготовка T-8с] TLS-соединение прогрето, сессия активна")
                            .await;
                    }
                    Ok(Err(err)) => {
                        this.append_log(&id, &format!("[Предупреждение T-8с] {err}"))
                            .await;
                    }
                    Err(_) => {
                        this.append_log(
                            &id,
                            "[Предупреждение T-8с] Таймаут прогрева — запуск строго по расписанию",
                        )
                        .await;
                    }
                }
            }

            sleep_until_utc(target_utc).await;
            this.execute_task_id(&id).await;
        });

        let mut timers = self.timers.lock().await;
        timers.insert(task_id.to_string(), handle);
    }

    async fn execute_task_id(self: &Arc<Self>, task_id: &str) {
        let (task_snapshot, settings) = {
            let mut guard = self.tasks.write().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == task_id) else {
                return;
            };
            if task.status == "running" {
                return;
            }
            task.status = "running".to_string();
            task.error_message = None;
            let cloned = task.clone();
            let _ = self.storage.save_tasks(&guard);
            let _ = self
                .app
                .emit("task-updated", serde_json::json!({ "task": &cloned }));
            (cloned, self.settings.read().await.clone())
        };

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let logger_self = Arc::clone(self);
        let log_task_id = task_id.to_string();
        let log_pump = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                logger_self.append_log(&log_task_id, &line).await;
            }
        });

        let outcome = execute_purchase(&self.avito, &task_snapshot, &settings, |msg| {
            let _ = tx.send(msg);
        })
        .await;
        drop(tx);
        let _ = log_pump.await;

        match outcome {
            Ok(res) => {
                let updated = {
                    let mut guard = self.tasks.write().await;
                    if let Some(task) = guard.iter_mut().find(|t| t.id == task_id) {
                        task.status = "paid".to_string();
                        task.order_number = Some(res.order_number);
                        task.payment_amount = Some(res.payment_amount);
                        task.qr_code = None;
                        task.error_message = None;
                        let cloned = task.clone();
                        let _ = self.storage.save_tasks(&guard);
                        Some(cloned)
                    } else {
                        None
                    }
                };
                if let Some(t) = updated {
                    let _ = self
                        .app
                        .emit("task-updated", serde_json::json!({ "task": &t }));
                }
            }
            Err(err) => {
                self.mark_task_purchase_error(task_id, &err.message, err.order_number, err.payment_amount)
                    .await;
            }
        }
    }

    async fn append_log(&self, task_id: &str, message: &str) {
        log::info!("[task:{task_id}] {message}");
        let entry = format_log(message);
        {
            let mut guard = self.tasks.write().await;
            if let Some(task) = guard.iter_mut().find(|t| t.id == task_id) {
                task.logs.push(entry.clone());
                let _ = self.storage.save_tasks(&guard);
            } else {
                return;
            }
        }
        let _ = self.app.emit(
            "task-log",
            serde_json::json!({
                "taskId": task_id,
                "log": entry,
            }),
        );
    }

    async fn mark_task_error(&self, task_id: &str, err_msg: &str) {
        self.mark_task_purchase_error(task_id, err_msg, None, None).await;
    }

    async fn mark_task_purchase_error(
        &self,
        task_id: &str,
        err_msg: &str,
        order_number: Option<String>,
        payment_amount: Option<String>,
    ) {
        log::error!("[task:{task_id}] {err_msg}");
        let log_entry = format_log(&format!("[Ошибка] {err_msg}"));
        let updated = {
            let mut guard = self.tasks.write().await;
            if let Some(task) = guard.iter_mut().find(|t| t.id == task_id) {
                task.status = "error".to_string();
                task.error_message = Some(err_msg.to_string());
                if order_number.is_some() {
                    task.order_number = order_number;
                }
                if payment_amount.is_some() {
                    task.payment_amount = payment_amount;
                }
                task.logs.push(log_entry);
                let cloned = task.clone();
                let _ = self.storage.save_tasks(&guard);
                Some(cloned)
            } else {
                None
            }
        };
        if let Some(t) = updated {
            let _ = self
                .app
                .emit("task-updated", serde_json::json!({ "task": &t }));
        }
    }
}
async fn sleep_until_utc(target_utc: DateTime<Utc>) {
    loop {
        let rem_ms = (target_utc - Utc::now()).num_milliseconds();
        if rem_ms <= 0 {
            return;
        }
        if rem_ms <= 30_000 {
            let deadline = tokio::time::Instant::now() + Duration::from_millis(rem_ms as u64);
            tokio::time::sleep_until(deadline).await;
            return;
        }
        let chunk_ms = (rem_ms - 15_000).min(60_000) as u64;
        tokio::time::sleep(Duration::from_millis(chunk_ms)).await;
    }
}

fn format_log(msg: &str) -> String {
    let ts = Local::now().format("%H:%M:%S%.3f");
    format!("[{ts}] {msg}")
}

fn format_local_time(iso: &str) -> String {
    if let Some(dt) = parse_schedule_time(iso) {
        dt.with_timezone(&Local)
            .format("%d.%m.%Y %H:%M:%S")
            .to_string()
    } else {
        iso.to_string()
    }
}

pub fn parse_schedule_time(input: &str) -> Option<DateTime<Utc>> {
    let s = input.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M"] {
        if let Ok(naive) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(local_dt) = Local.from_local_datetime(&naive).earliest() {
                return Some(local_dt.with_timezone(&Utc));
            }
        }
    }
    None
}

pub fn normalize_schedule_iso(input: &str) -> Option<String> {
    parse_schedule_time(input).map(|dt| dt.to_rfc3339())
}
