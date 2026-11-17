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
use crate::queue::{QueueCoordinator, QueueTicket, QueueUpdate};
use crate::storage::Storage;

pub struct TaskScheduler {
    app: AppHandle,
    storage: Arc<Storage>,
    avito: Arc<AvitoClient>,
    proxy_manager: Arc<ProxyManager>,
    tasks: RwLock<Vec<Task>>,
    settings: RwLock<Settings>,
    timers: Mutex<HashMap<String, JoinHandle<()>>>,
    dispatch: Mutex<()>,
    queues: Arc<QueueCoordinator>,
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
        for task in &mut tasks {
            if task.status == "paid" {
                task.queue_state = None;
            }
            if holds_queue(task) && task.status != "paid" {
                task.queue_state = Some("payment_unconfirmed".into());
                task.archived = false;
                changed = true;
            }
        }
        archive_finished_tasks_on_startup(&mut tasks);
        normalize_task_order(&mut tasks);
        if changed || !tasks.is_empty() {
            let _ = storage.save_tasks(&tasks);
        }

        let (updates_tx, mut updates_rx) = tokio::sync::mpsc::unbounded_channel::<QueueUpdate>();
        let queues = QueueCoordinator::new(Arc::clone(&avito), updates_tx, &tasks);
        let scheduler = Arc::new(Self {
            app,
            storage,
            avito,
            proxy_manager,
            tasks: RwLock::new(tasks),
            settings: RwLock::new(settings),
            timers: Mutex::new(HashMap::new()),
            dispatch: Mutex::new(()),
            queues,
        });
        let weak = Arc::downgrade(&scheduler);
        tauri::async_runtime::spawn(async move {
            while let Some(update) = updates_rx.recv().await {
                let Some(scheduler) = weak.upgrade() else {
                    break;
                };
                scheduler.apply_queue_update(update).await;
            }
        });
        scheduler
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
            return Err(
                "Аккаунт Авито не авторизован. Нажмите «Войти в Авито» в шапке.".to_string(),
            );
        }
        let settings = self.settings.read().await.clone();
        if !settings.is_valid() {
            return Err(
                "Перед планированием необходимо заполнить настройки пользователя".to_string(),
            );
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

        let mut task = Task {
            position: 0,
            archived: false,
            queue_id: info.queue_id.clone(),
            queue_state: None,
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
            task.position = next_position(&guard, &task.scheduled_at);
            guard.push(task.clone());
            normalize_task_order(&mut guard);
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

            if task.status == "running" || holds_queue(task) {
                return Err("Нельзя редактировать задачу во время выполнения".to_string());
            }
            if task.status == "paid" || task.status == "awaiting_payment" {
                return Err("Заказ по этой задаче уже оформлен — создайте новую задачу".to_string());
            }
            if let Some(new_url) = validated_url {
                if new_url != task.url {
                    task.url = new_url;
                    task.queue_id = None;
                    task.logs
                        .push(format_log("[Обновлено] Ссылка на объявление изменена"));
                }
            }
            if let Some(iso) = validated_iso {
                if task.scheduled_at != iso {
                    task.position = u32::MAX;
                }
                task.scheduled_at = iso;
            }
            if task.status == "error" || task.status == "pending" {
                task.status = "pending".to_string();
                task.archived = false;
                task.queue_state = None;
                task.error_message = None;
                task.logs.push(format_log(&format!(
                    "[Обновлено] Новое время запуска: {}",
                    format_local_time(&task.scheduled_at)
                )));
            }
            let cloned = task.clone();
            normalize_task_order(&mut guard);
            let cloned = guard.iter().find(|t| t.id == cloned.id).unwrap().clone();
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
        let _dispatch = self.dispatch.lock().await;
        if self
            .tasks
            .read()
            .await
            .iter()
            .any(|t| t.id == task_id && (t.status == "running" || holds_queue(t)))
        {
            return Err(
                "Нельзя удалить выполняющуюся покупку или задачу с неподтверждённой оплатой".into(),
            );
        }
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

    pub async fn clear_all_tasks(&self) -> Result<(), String> {
        let _dispatch = self.dispatch.lock().await;
        if self
            .tasks
            .read()
            .await
            .iter()
            .any(|t| t.status == "running" || holds_queue(t))
        {
            return Err(
                "Дождитесь завершения покупок и подтверждения оплаты перед очисткой данных".into(),
            );
        }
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
        Ok(())
    }

    pub async fn run_task_now(self: &Arc<Self>, task_id: &str) -> Result<(), String> {
        if !self.avito.has_sessid().await {
            return Err(
                "Аккаунт Авито не авторизован. Нажмите «Войти в Авито» в шапке.".to_string(),
            );
        }
        {
            let guard = self.tasks.read().await;
            let task = guard
                .iter()
                .find(|t| t.id == task_id)
                .ok_or_else(|| "Задача не найдена".to_string())?;
            if task.status == "running" || holds_queue(task) {
                return Err("Задача уже выполняется".to_string());
            }
            if task.status == "paid" {
                return Err("Заказ по этой задаче уже оплачен".to_string());
            }
        }
        self.cancel_timer(task_id).await;
        let this = Arc::clone(self);
        let id = task_id.to_string();
        tokio::spawn(async move {
            let _dispatch = this.dispatch.lock().await;
            this.start_task(&id, true).await;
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
                    this.append_log(
                        &id,
                        "[Подготовка T-12м] Проверка и обновление пула прокси...",
                    )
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
                        this.append_log(
                            &id,
                            "[Подготовка T-8с] TLS-соединение прогрето, сессия активна",
                        )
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
            this.timers.lock().await.remove(&id);
            this.dispatch_due().await;
        });

        let mut timers = self.timers.lock().await;
        timers.insert(task_id.to_string(), handle);
    }

    async fn dispatch_due(self: &Arc<Self>) {
        let _dispatch = self.dispatch.lock().await;
        let ids: Vec<String> = self
            .tasks
            .read()
            .await
            .iter()
            .filter(|t| task_ready(t, Utc::now()))
            .map(|t| t.id.clone())
            .collect();
        for id in ids {
            self.start_task(&id, false).await;
        }
    }

    async fn start_task(self: &Arc<Self>, task_id: &str, manual: bool) {
        let (task_snapshot, settings) = {
            let mut guard = self.tasks.write().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == task_id) else {
                return;
            };
            if task.status == "running"
                || task.status == "paid"
                || holds_queue(task)
                || (!manual && !task_ready(task, Utc::now()))
            {
                return;
            }
            task.status = "running".to_string();
            task.archived = false;
            task.queue_state = None;
            task.error_message = None;
            let cloned = task.clone();
            let _ = self.storage.save_tasks(&guard);
            let _ = self
                .app
                .emit("task-updated", serde_json::json!({ "task": &cloned }));
            (cloned, self.settings.read().await.clone())
        };

        let started = std::time::Instant::now();
        let scheduled_lag_ms = parse_schedule_time(&task_snapshot.scheduled_at)
            .map(|at| (Utc::now() - at).num_milliseconds());
        log::info!(
            "[task:{task_id}] dispatch manual={manual} scheduled_lag_ms={scheduled_lag_ms:?} position={}",
            task_snapshot.position
        );
        let info = match crate::logger::TASK_ID
            .scope(
                task_id.to_owned(),
                self.avito.check_item(&task_snapshot.url),
            )
            .await
        {
            Ok(info) => info,
            Err(err) => {
                log::warn!(
                    "[task:{task_id}] stage=item_check outcome=failed elapsed_ms={}",
                    started.elapsed().as_millis()
                );
                self.mark_task_error(task_id, &err).await;
                return;
            }
        };
        log::info!(
            "[task:{task_id}] stage=item_check elapsed_ms={} delivery_supported={} queue_detected={}",
            started.elapsed().as_millis(),
            info.is_delivery_supported,
            info.queue_id.is_some()
        );
        let ticket = info
            .queue_id
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(|qid| {
                self.queues.submit(
                    task_id,
                    qid,
                    crate::avito_client::extract_item_id(&task_snapshot.url).unwrap_or_default(),
                    &task_snapshot.url,
                    &task_snapshot.scheduled_at,
                )
            });
        {
            let mut tasks = self.tasks.write().await;
            if let Some(task) = tasks.iter_mut().find(|t| t.id == task_id) {
                task.queue_id = info.queue_id;
            }
            let _ = self.storage.save_tasks(&tasks);
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            this.execute_prepared(task_snapshot, settings, ticket).await;
        });
    }

    async fn execute_prepared(
        self: &Arc<Self>,
        task_snapshot: Task,
        settings: Settings,
        ticket: Option<QueueTicket>,
    ) {
        let task_id = task_snapshot.id.as_str();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
        let logger_self = Arc::clone(self);
        let log_task_id = task_id.to_string();
        let log_pump = tokio::spawn(async move {
            while let Some(line) = rx.recv().await {
                logger_self.append_log(&log_task_id, &line).await;
            }
        });

        let outcome = crate::logger::TASK_ID
            .scope(
                task_id.to_owned(),
                execute_purchase(
                    &self.avito,
                    &task_snapshot,
                    &settings,
                    &self.queues,
                    ticket,
                    |msg| {
                        let _ = tx.send(msg);
                    },
                ),
            )
            .await;
        drop(tx);
        let _ = log_pump.await;

        self.queues.finish(task_id, outcome.is_ok());
        match outcome {
            Ok(res) => {
                let updated = {
                    let mut guard = self.tasks.write().await;
                    if let Some(task) = guard.iter_mut().find(|t| t.id == task_id) {
                        task.status = "paid".to_string();
                        // Keep the completed card visible for the rest of this session.
                        task.archived = false;
                        task.queue_state = None;
                        task.order_number = Some(res.order_number);
                        task.payment_amount = Some(res.payment_amount);
                        task.qr_code = None;
                        task.error_message = None;
                        let cloned = task.clone();
                        normalize_task_order(&mut guard);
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
                self.mark_task_purchase_error(
                    task_id,
                    &err.message,
                    err.order_number,
                    err.payment_amount,
                )
                .await;
            }
        }
    }

    pub async fn reorder_task(&self, task_id: &str, target_id: &str) -> Result<Vec<Task>, String> {
        let _dispatch = self.dispatch.lock().await;
        let mut tasks = self.tasks.write().await;
        let mut reordered = tasks.clone();
        normalize_task_order(&mut reordered);
        move_task(&mut reordered, task_id, target_id)?;
        self.storage.save_tasks(&reordered)?;
        *tasks = reordered;
        let result = tasks.clone();
        let _ = self
            .app
            .emit("tasks-reordered", serde_json::json!({ "tasks": &result }));
        Ok(result)
    }

    pub async fn recheck_queue_payment(&self, task_id: &str) -> Result<(), String> {
        let purchase_id = {
            let tasks = self.tasks.read().await;
            let task = tasks
                .iter()
                .find(|t| t.id == task_id)
                .ok_or("Задача не найдена")?;
            if task.status != "error" || !holds_queue(task) {
                return Err("Проверка доступна для прерванной покупки с занятой очередью".into());
            }
            task.order_number
                .clone()
                .ok_or("Заказ ещё не был создан. Авито не подтвердил освобождение очереди")?
        };
        let response = self
            .avito
            .send_avito_request(
                wreq::Method::GET,
                "https://www.avito.ru/web/2/order/success?paymentMethodId=8",
                &[
                    ("Accept", "application/json"),
                    (
                        "Referer",
                        "https://www.avito.ru/order/success?paymentMethodId=8",
                    ),
                ],
                None,
                10,
            )
            .await?;
        let value: serde_json::Value = serde_json::from_str(&response.body)
            .map_err(|_| "Авито вернул некорректный ответ проверки оплаты")?;
        if response.status != 200
            || !crate::checkout::success_matches_purchase(&value, &purchase_id)
        {
            return Err(
                "Авито не подтвердил оплату именно этого заказа. Очередь остаётся занятой".into(),
            );
        }
        let (order, amount, paid, _) = crate::checkout::extract_order_success_info(&value)
            .ok_or("Не удалось прочитать статус заказа")?;
        if !paid {
            return Err("Заказ ещё не оплачен. Очередь остаётся занятой".into());
        }
        {
            let mut tasks = self.tasks.write().await;
            let task = tasks
                .iter_mut()
                .find(|t| t.id == task_id)
                .ok_or("Задача не найдена")?;
            task.status = "paid".into();
            task.archived = false;
            task.queue_state = None;
            task.error_message = None;
            if order.is_some() {
                task.order_number = order;
            }
            if let Some(amount) = amount {
                task.payment_amount = Some(format!("{amount} ₽"));
            }
            let cloned = task.clone();
            self.storage.save_tasks(&tasks)?;
            let _ = self
                .app
                .emit("task-updated", serde_json::json!({"task": cloned}));
        }
        self.queues.finish(task_id, true);
        self.append_log(
            task_id,
            "[Оплата] Оплата подтверждена Авито. Очередь освобождена",
        )
        .await;
        Ok(())
    }

    async fn apply_queue_update(&self, mut update: QueueUpdate) {
        let mut saved = Err("Задача очереди не найдена".to_string());
        {
            let mut tasks = self.tasks.write().await;
            if let Some(task) = tasks.iter_mut().find(|t| t.id == update.task_id) {
                if task.status == "paid" {
                    return;
                }
                if !update.state.is_empty() {
                    task.queue_state = Some(update.state.clone());
                }
                if !update.queue_id.is_empty() {
                    task.queue_id = Some(update.queue_id);
                }
                if update.order_number.is_some() {
                    task.order_number = update.order_number;
                }
                if update.payment_amount.is_some() {
                    task.payment_amount = update.payment_amount;
                }
                if update.state == "payment_unconfirmed" {
                    task.archived = false;
                }
                let cloned = task.clone();
                normalize_task_order(&mut tasks);
                saved = self.storage.save_tasks(&tasks);
                let _ = self
                    .app
                    .emit("task-updated", serde_json::json!({"task": cloned}));
            }
        }
        if let Some(ack) = update.persisted.take() {
            let _ = ack.send(saved);
        }
        self.append_log(&update.task_id, &format!("[Очередь] {}", update.message))
            .await;
    }

    async fn append_log(&self, task_id: &str, message: &str) {
        log::info!("[task:{task_id}] {message}");
        let entry = format_log(&crate::logger::redact_sensitive(message));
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
        self.mark_task_purchase_error(task_id, err_msg, None, None)
            .await;
    }

    async fn mark_task_purchase_error(
        &self,
        task_id: &str,
        err_msg: &str,
        order_number: Option<String>,
        payment_amount: Option<String>,
    ) {
        log::error!("[task:{task_id}] {err_msg}");
        let sanitized_error = crate::logger::redact_sensitive(err_msg);
        let log_entry = format_log(&format!("[Ошибка] {sanitized_error}"));
        let updated = {
            let mut guard = self.tasks.write().await;
            if let Some(task) = guard.iter_mut().find(|t| t.id == task_id) {
                task.status = "error".to_string();
                task.archived = false;
                task.error_message = Some(sanitized_error);
                if order_number.is_some() {
                    task.order_number = order_number;
                }
                if payment_amount.is_some() {
                    task.payment_amount = payment_amount;
                }
                task.logs.push(log_entry);
                let cloned = task.clone();
                normalize_task_order(&mut guard);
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
    for fmt in [
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%dT%H:%M",
    ] {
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

fn holds_queue(task: &Task) -> bool {
    matches!(
        task.queue_state.as_deref(),
        Some("passedQueue" | "payment_unconfirmed")
    )
}

fn archive_finished_tasks_on_startup(tasks: &mut [Task]) {
    for task in tasks {
        if matches!(task.status.as_str(), "paid" | "error") && !holds_queue(task) {
            task.archived = true;
        }
    }
}

fn task_ready(task: &Task, now: DateTime<Utc>) -> bool {
    task.status == "pending"
        && !task.archived
        && parse_schedule_time(&task.scheduled_at).is_some_and(|at| at <= now)
}

fn next_position(tasks: &[Task], scheduled_at: &str) -> u32 {
    tasks
        .iter()
        .filter(|t| !t.archived && t.scheduled_at == scheduled_at)
        .map(|t| t.position)
        .max()
        .map_or(0, |p| p.saturating_add(1))
}

fn normalize_task_order(tasks: &mut [Task]) {
    tasks.sort_by(|a, b| {
        a.archived
            .cmp(&b.archived)
            .then_with(|| {
                parse_schedule_time(&a.scheduled_at).cmp(&parse_schedule_time(&b.scheduled_at))
            })
            .then_with(|| a.position.cmp(&b.position))
            .then_with(|| a.created_at.cmp(&b.created_at))
    });
    let mut position = 0;
    for i in 0..tasks.len() {
        if i == 0
            || tasks[i].scheduled_at != tasks[i - 1].scheduled_at
            || tasks[i].archived != tasks[i - 1].archived
        {
            position = 0;
        }
        tasks[i].position = position;
        position += 1;
    }
}

fn move_task(tasks: &mut Vec<Task>, id: &str, target: &str) -> Result<(), String> {
    let from = tasks
        .iter()
        .position(|t| t.id == id)
        .ok_or("Задача не найдена")?;
    let to = tasks
        .iter()
        .position(|t| t.id == target)
        .ok_or("Задача не найдена")?;
    let time = tasks[from].scheduled_at.clone();
    if tasks[from.min(to)..=from.max(to)]
        .iter()
        .any(|t| t.archived || t.status != "pending" || t.scheduled_at != time)
    {
        return Err(
            "Перетаскивать можно только ожидающие покупки с одинаковым временем запуска".into(),
        );
    }
    let task = tasks.remove(from);
    tasks.insert(to, task);
    for (position, task) in tasks.iter_mut().enumerate() {
        task.position = position as u32;
    }
    normalize_task_order(tasks);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_tasks_are_archived_only_when_loading_the_next_session() {
        let mut paid = task("paid", "2026-11-16T10:00:00Z", 0);
        paid.status = "paid".into();
        let mut failed = paid.clone();
        failed.id = "failed".into();
        failed.status = "error".into();
        let mut held = failed.clone();
        held.id = "held".into();
        held.queue_state = Some("payment_unconfirmed".into());
        let pending = task("pending", "2026-11-16T11:00:00Z", 0);
        let current_session = vec![paid, failed, held, pending];
        assert!(current_session.iter().all(|task| !task.archived));
        let saved = serde_json::to_string(&current_session).unwrap();
        let mut next_session: Vec<Task> = serde_json::from_str(&saved).unwrap();
        archive_finished_tasks_on_startup(&mut next_session);
        assert!(next_session[0].archived);
        assert!(next_session[1].archived);
        assert!(
            !next_session[2].archived,
            "unconfirmed queue payment must remain visible"
        );
        assert!(
            !next_session[3].archived,
            "pending purchases must remain active"
        );
    }

    fn task(id: &str, time: &str, position: u32) -> Task {
        serde_json::from_value(serde_json::json!({
            "id": id, "url": "https://www.avito.ru/item_1234567890", "title": id,
            "scheduledAt": normalize_schedule_iso(time).unwrap(), "status": "pending",
            "position": position, "createdAt": "2026-11-16T00:00:00Z"
        }))
        .unwrap()
    }

    #[test]
    fn ordered_insertion_places_new_items_after_peers_and_archive_at_bottom() {
        let early = "2026-11-16T10:00:00Z";
        let late = "2026-11-16T11:00:00Z";
        let mut archived = task("old", "2026-11-15T00:00:00Z", 0);
        archived.archived = true;
        let mut tasks = vec![
            task("late", late, 0),
            archived,
            task("a", early, 0),
            task("b", early, 1),
        ];
        let new = task(
            "new",
            early,
            next_position(&tasks, &normalize_schedule_iso(early).unwrap()),
        );
        tasks.push(new);
        normalize_task_order(&mut tasks);
        assert_eq!(
            tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "new", "late", "old"]
        );
        let saved = serde_json::to_string(&tasks).unwrap();
        let restored: Vec<Task> = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored[2].position, 2);
        assert!(restored[4].archived);
    }

    #[test]
    fn reordering_moves_only_through_pending_peers_of_same_time() {
        let time = "2026-11-16T10:00:00Z";
        let mut tasks = vec![
            task("a", time, 0),
            task("b", time, 1),
            task("c", time, 2),
            task("later", "2026-11-16T10:00:01Z", 0),
        ];
        move_task(&mut tasks, "c", "a").unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["c", "a", "b", "later"]
        );
        assert!(move_task(&mut tasks, "c", "later").is_err());
        tasks[1].status = "running".into();
        assert!(move_task(&mut tasks, "c", "b").is_err());
        tasks[1].status = "pending".into();
        tasks[1].archived = true;
        assert!(move_task(&mut tasks, "c", "a").is_err());
    }

    #[test]
    fn old_tasks_deserialize_and_payment_ownership_survives_serialization() {
        let mut old = task("a", "2026-11-16T10:00:00Z", 0);
        assert!(!old.archived);
        assert!(old.queue_id.is_none());
        assert!(!holds_queue(&old));
        old.queue_state = Some("passedQueue".into());
        let restored: Task = serde_json::from_str(&serde_json::to_string(&old).unwrap()).unwrap();
        assert!(holds_queue(&restored));
        assert_eq!(
            normalize_schedule_iso("2026-11-16T13:00:00+03:00"),
            normalize_schedule_iso("2026-11-16T10:00:00Z")
        );
    }

    #[test]
    fn rescheduled_task_is_rechecked_before_claiming_a_dispatch_snapshot() {
        let now = parse_schedule_time("2026-11-16T10:00:00Z").unwrap();
        let mut task = task("a", "2026-11-16T10:00:00Z", 0);
        assert!(task_ready(&task, now));
        task.scheduled_at = "2026-11-16T11:00:00Z".into();
        assert!(!task_ready(&task, now));
        task.scheduled_at = now.to_rfc3339();
        task.status = "running".into();
        assert!(!task_ready(&task, now));
        task.status = "pending".into();
        task.archived = true;
        assert!(!task_ready(&task, now));
    }
}
