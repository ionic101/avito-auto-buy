//! One account has one queue ticket, even when several items share a queue UUID.
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use wreq::Method;

use crate::avito_client::AvitoClient;
use crate::checkout::{QueueStatusResponse, QueueStatusSuccess};

pub struct QueueUpdate {
    pub task_id: String,
    pub queue_id: String,
    pub state: String,
    pub message: String,
    pub persisted: Option<oneshot::Sender<Result<(), String>>>,
    pub order_number: Option<String>,
    pub payment_amount: Option<String>,
}

pub struct QueueTicket(oneshot::Receiver<Result<(), String>>);

impl QueueTicket {
    pub async fn wait(self) -> Result<(), String> {
        self.0
            .await
            .unwrap_or_else(|_| Err("Координатор очереди остановлен".into()))
    }
}

struct Request {
    task_id: String,
    queue_id: String,
    item_id: i64,
    referer: String,
    wave: String,
    reply: Option<oneshot::Sender<Result<(), String>>>,
    deadline: Instant,
    considered: bool,
}

enum Command {
    Submit(Request),
    Finish { task_id: String, paid: bool },
}

pub struct QueueCoordinator {
    tx: mpsc::UnboundedSender<Command>,
    updates: mpsc::UnboundedSender<QueueUpdate>,
}

type ResponseFuture<'a> =
    Pin<Box<dyn Future<Output = Result<QueueStatusSuccess, String>> + Send + 'a>>;

trait QueueTransport: Send + Sync + 'static {
    fn request<'a>(&'a self, request: &'a Request, switch: bool) -> ResponseFuture<'a>;
}

struct AvitoTransport(Arc<AvitoClient>);

impl QueueTransport for AvitoTransport {
    fn request<'a>(&'a self, request: &'a Request, switch: bool) -> ResponseFuture<'a> {
        Box::pin(async move {
            let path = if switch { "web/1" } else { "web/2" };
            let action = if switch { "switch" } else { "status" };
            let url = format!(
                "https://www.avito.ru/{path}/queue/{}/{action}",
                request.queue_id
            );
            let payload = serde_json::json!({
                "itemIdsWithQuantity": [{"itemId": request.item_id, "quantity": 1}]
            });
            let http = crate::logger::TASK_ID
                .scope(
                    request.task_id.clone(),
                    self.0.send_avito_request(
                        Method::POST,
                        &url,
                        &[
                            ("Accept", "application/json, text/plain, */*"),
                            ("Content-Type", "application/json"),
                            ("Origin", "https://www.avito.ru"),
                            ("Referer", &request.referer),
                        ],
                        Some(&payload),
                        15,
                    ),
                )
                .await?;
            if !(200..300).contains(&http.status) {
                return Err(format!("Очередь Авито: HTTP {}", http.status));
            }
            serde_json::from_str::<QueueStatusResponse>(&http.body)
                .map_err(|err| {
                    format!(
                        "Некорректный ответ очереди Авито: {err}; {}",
                        crate::logger::response_summary(&http.body)
                    )
                })?
                .success
                .ok_or_else(|| "В ответе очереди нет success".into())
        })
    }
}

#[derive(Default)]
struct Plan {
    pending: VecDeque<Request>,
    active: Option<Request>,
    state: String,
    switch: bool,
    errors: usize,
}

impl Plan {
    fn yield_target(&self) -> Option<usize> {
        if self.state != "inQueueLowPurchaseChance" {
            return None;
        }
        let active = self.active.as_ref()?;
        self.pending
            .iter()
            .position(|p| !p.considered && p.wave == active.wave)
    }

    fn promote(&mut self) {
        self.active = self.pending.pop_front();
        if let Some(active) = &mut self.active {
            active.considered = true;
        }
        self.state.clear();
        self.errors = 0;
    }
}

impl QueueCoordinator {
    pub fn new(
        avito: Arc<AvitoClient>,
        updates: mpsc::UnboundedSender<QueueUpdate>,
        tasks: &[crate::models::Task],
    ) -> Arc<Self> {
        let mut plan = Plan::default();
        // A restart is not evidence of payment. Preserve an uncertain server ticket.
        if let Some(task) = tasks.iter().find(|t| {
            t.status != "paid"
                && matches!(
                    t.queue_state.as_deref(),
                    Some("passedQueue" | "payment_unconfirmed")
                )
        }) {
            plan.active = Some(Request {
                task_id: task.id.clone(),
                queue_id: task.queue_id.clone().unwrap_or_default(),
                item_id: crate::avito_client::extract_item_id(&task.url).unwrap_or_default(),
                referer: task.url.clone(),
                wave: task.scheduled_at.clone(),
                reply: None,
                deadline: Instant::now(),
                considered: true,
            });
            plan.state = "passedQueue".into();
        }
        Self::start(AvitoTransport(avito), updates, plan)
    }

    fn start<T: QueueTransport>(
        transport: T,
        updates: mpsc::UnboundedSender<QueueUpdate>,
        plan: Plan,
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::unbounded_channel();
        tauri::async_runtime::spawn(drive(transport, rx, updates.clone(), plan));
        Arc::new(Self { tx, updates })
    }

    pub fn submit(
        &self,
        task_id: &str,
        queue_id: &str,
        item_id: i64,
        referer: &str,
        wave: &str,
    ) -> QueueTicket {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(Command::Submit(Request {
            task_id: task_id.into(),
            queue_id: queue_id.into(),
            item_id,
            referer: referer.into(),
            wave: wave.into(),
            reply: Some(tx),
            deadline: Instant::now() + Duration::from_secs(600),
            considered: false,
        }));
        QueueTicket(rx)
    }

    pub fn finish(&self, task_id: &str, paid: bool) {
        let _ = self.tx.send(Command::Finish {
            task_id: task_id.into(),
            paid,
        });
    }

    pub async fn record_order(
        &self,
        task_id: &str,
        purchase_id: &str,
        amount: i64,
    ) -> Result<(), String> {
        let (tx, rx) = oneshot::channel();
        self.updates
            .send(QueueUpdate {
                task_id: task_id.into(),
                queue_id: String::new(),
                state: String::new(),
                message: "Созданный заказ сохранён до начала оплаты".into(),
                persisted: Some(tx),
                order_number: Some(purchase_id.into()),
                payment_amount: Some(format!("{amount} ₽")),
            })
            .map_err(|_| "Не удалось сохранить созданный заказ")?;
        rx.await
            .unwrap_or_else(|_| Err("Не удалось сохранить созданный заказ".into()))
    }
}

fn update(
    updates: &mpsc::UnboundedSender<QueueUpdate>,
    request: &Request,
    state: &str,
    message: &str,
) {
    let _ = updates.send(QueueUpdate {
        task_id: request.task_id.clone(),
        state: state.into(),
        message: message.into(),
        queue_id: request.queue_id.clone(),
        persisted: None,
        order_number: None,
        payment_amount: None,
    });
}

fn command(plan: &mut Plan, cmd: Command, updates: &mpsc::UnboundedSender<QueueUpdate>) {
    match cmd {
        Command::Submit(mut request) => {
            if plan
                .active
                .as_ref()
                .is_some_and(|a| a.task_id == request.task_id)
            {
                // Checkout may rediscover the same queue after it has been passed.
                if let Some(reply) = request.reply.take() {
                    let _ = reply.send(if plan.state == "passedQueue" {
                        Ok(())
                    } else {
                        Err("Задача уже зарегистрирована в очереди".into())
                    });
                }
                return;
            }
            update(
                updates,
                &request,
                "waiting",
                "Ожидает своей очереди в группе покупок",
            );
            plan.pending.push_back(request);
        }
        Command::Finish { task_id, paid } => {
            plan.pending.retain(|r| r.task_id != task_id);
            if plan.active.as_ref().is_some_and(|a| a.task_id == task_id) {
                if plan.state == "passedQueue" && !paid {
                    update(
                        updates,
                        plan.active.as_ref().unwrap(),
                        "payment_unconfirmed",
                        "Оплата не подтверждена. Очередь остаётся занятой; следующие товары ожидают",
                    );
                } else {
                    // A failed request does not prove that the server released its ticket.
                    plan.switch = !paid;
                    plan.active = None;
                    plan.state.clear();
                }
            }
        }
    }
}

async fn drive<T: QueueTransport>(
    transport: T,
    mut rx: mpsc::UnboundedReceiver<Command>,
    updates: mpsc::UnboundedSender<QueueUpdate>,
    mut plan: Plan,
) {
    let mut next_poll = Instant::now();
    loop {
        while let Ok(cmd) = rx.try_recv() {
            command(&mut plan, cmd, &updates);
        }
        if plan.active.is_none() && !plan.pending.is_empty() {
            plan.promote();
            next_poll = Instant::now();
        }
        if let Some(target) = plan.yield_target() {
            let mut previous = plan.active.take().unwrap();
            previous.considered = true;
            update(
                &updates,
                &previous,
                "deferred",
                "Шанс мал: товар перенесён в конец группы покупок",
            );
            let mut next = plan.pending.remove(target).unwrap();
            next.considered = true;
            plan.pending.push_back(previous);
            plan.active = Some(next);
            plan.state.clear();
            plan.errors = 0;
            plan.switch = true;
            next_poll = Instant::now();
        }
        if matches!(plan.state.as_str(), "inQueue" | "passedQueue") {
            let mut newly_deferred = VecDeque::new();
            for mut request in std::mem::take(&mut plan.pending) {
                if !request.considered {
                    update(
                        &updates,
                        &request,
                        "deferred",
                        "Предыдущий товар сохраняет очередь: покупка отложена в конец группы",
                    );
                    request.considered = true;
                    newly_deferred.push_back(request);
                } else {
                    plan.pending.push_back(request);
                }
            }
            plan.pending.append(&mut newly_deferred);
        }
        if plan.active.is_none() || plan.state == "passedQueue" {
            match rx.recv().await {
                Some(cmd) => {
                    command(&mut plan, cmd, &updates);
                    continue;
                }
                None => return,
            }
        }
        tokio::select! {
            cmd = rx.recv() => match cmd {
                Some(cmd) => { command(&mut plan, cmd, &updates); continue; }
                None => return,
            },
            _ = tokio::time::sleep_until(next_poll) => {}
        }
        let active = plan.active.as_mut().unwrap();
        let response = if Instant::now() >= active.deadline {
            Err("Превышено время ожидания в очереди (10 мин)".into())
        } else {
            transport.request(active, plan.switch).await
        };
        let mut failure = None;
        match response {
            Ok(success) => {
                match success.status.as_str() {
                    "inQueueInOtherQueue" => {
                        if plan.switch {
                            plan.errors += 1;
                            if plan.errors >= 4 {
                                failure = Some(
                                    "Авито не подтвердил переключение очереди после 4 попыток"
                                        .into(),
                                );
                            }
                        }
                        plan.switch = true;
                        next_poll = Instant::now() + Duration::from_millis(500);
                    }
                    "inQueueSwitchFailed" => {
                        failure = Some("Авито отказал в переключении очереди".into());
                    }
                    "inQueueOos" | "inQueueAlreadyPurchased" => {
                        failure = Some(if success.status == "inQueueOos" {
                            "Авито сообщил, что товар раскуплен (inQueueOos)".into()
                        } else {
                            "Авито сообщил, что товар уже приобретён (inQueueAlreadyPurchased)"
                                .into()
                        });
                    }
                    "passedQueue" => {
                        plan.errors = 0;
                        plan.state = success.status;
                        plan.switch = false;
                        // Persist ownership before allowing any order/payment side effects.
                        let (tx, rx) = oneshot::channel();
                        let _ = updates.send(QueueUpdate {
                            task_id: active.task_id.clone(),
                            queue_id: active.queue_id.clone(),
                            state: "passedQueue".into(),
                            message: "Очередь пройдена. Место удерживается до оплаты".into(),
                            persisted: Some(tx),
                            order_number: None,
                            payment_amount: None,
                        });
                        let saved = rx.await.unwrap_or_else(|_| {
                            Err("Не удалось сохранить состояние очереди".into())
                        });
                        if let Some(reply) = active.reply.take() {
                            let _ = reply.send(saved);
                        }
                    }
                    _ => {
                        plan.errors = 0;
                        // Unknown statuses never authorize checkout or preemption.
                        plan.state = if success.status == "inQueueLowPurchaseChance" {
                            "inQueueLowPurchaseChance".into()
                        } else {
                            "inQueue".into()
                        };
                        plan.switch = false;
                        update(
                            &updates,
                            active,
                            &plan.state,
                            if plan.state == "inQueueLowPurchaseChance" {
                                "В очереди: шанс на покупку мал"
                            } else {
                                "В очереди: ожидаем разрешения на покупку"
                            },
                        );
                        let poll_interval =
                            Duration::from_secs(success.polling_interval_sec.clamp(2, 5));
                        log::info!(
                            "[task:{}] [Очередь] Статус Авито: {}; следующий опрос через {} с",
                            active.task_id,
                            success.status,
                            poll_interval.as_secs(),
                        );
                        next_poll = Instant::now() + poll_interval;
                    }
                }
            }
            Err(err) => {
                plan.errors += 1;
                // A transport failure invalidates the last low-chance observation.
                plan.state = "unknown".into();
                update(
                    &updates,
                    active,
                    "unknown",
                    &format!("Ошибка очереди: {err}"),
                );
                if plan.errors >= 4 || Instant::now() >= active.deadline {
                    failure = Some(err);
                }
                next_poll = Instant::now() + Duration::from_secs(3);
            }
        }
        if let Some(err) = failure {
            if let Some(reply) = active.reply.take() {
                let _ = reply.send(Err(err.clone()));
            }
            update(&updates, active, "failed", &err);
            plan.active = None;
            plan.state.clear();
            plan.switch = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Call {
        task: String,
        item: i64,
        switch: bool,
        reply: oneshot::Sender<Result<QueueStatusSuccess, String>>,
    }

    impl Call {
        fn respond(self, status: &str) {
            self.reply
                .send(Ok(QueueStatusSuccess {
                    status: status.into(),
                    polling_interval_sec: 5,
                    content: None,
                }))
                .unwrap();
        }
    }

    struct FakeTransport(mpsc::UnboundedSender<Call>);
    impl QueueTransport for FakeTransport {
        fn request<'a>(&'a self, request: &'a Request, switch: bool) -> ResponseFuture<'a> {
            Box::pin(async move {
                let (tx, rx) = oneshot::channel();
                self.0
                    .send(Call {
                        task: request.task_id.clone(),
                        item: request.item_id,
                        switch,
                        reply: tx,
                    })
                    .unwrap();
                rx.await.unwrap()
            })
        }
    }

    fn harness() -> (
        QueueCoordinator,
        mpsc::UnboundedReceiver<Call>,
        tokio::task::JoinHandle<()>,
    ) {
        let (calls_tx, calls_rx) = mpsc::unbounded_channel();
        let (updates_tx, mut updates_rx) = mpsc::unbounded_channel::<QueueUpdate>();
        tokio::spawn(async move {
            while let Some(update) = updates_rx.recv().await {
                if let Some(ack) = update.persisted {
                    let _ = ack.send(Ok(()));
                }
            }
        });
        let (tx, rx) = mpsc::unbounded_channel();
        let coordinator_updates = updates_tx.clone();
        let driver = tokio::spawn(drive(
            FakeTransport(calls_tx),
            rx,
            updates_tx,
            Plan::default(),
        ));
        (
            QueueCoordinator {
                tx,
                updates: coordinator_updates,
            },
            calls_rx,
            driver,
        )
    }

    fn submit(coordinator: &QueueCoordinator, id: &str, item: i64) -> QueueTicket {
        coordinator.submit(
            id,
            "shared-campaign-uuid",
            item,
            "https://www.avito.ru/item",
            "wave-1",
        )
    }

    #[tokio::test(start_paused = true)]
    async fn only_item_keeps_polling_at_low_chance_and_can_proceed_to_checkout() {
        let (coordinator, mut calls, driver) = harness();
        let ticket = submit(&coordinator, "a", 11);
        let started = Instant::now();

        for attempt in 0..3 {
            let call = calls.recv().await.unwrap();
            assert_eq!(
                (call.task.as_str(), call.item, call.switch),
                ("a", 11, false)
            );
            assert_eq!(started.elapsed(), Duration::from_secs(5 * attempt));
            call.respond(if attempt < 2 {
                "inQueueLowPurchaseChance"
            } else {
                "passedQueue"
            });
        }

        ticket.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn low_chance_moves_old_items_to_tail_without_livelock_and_shared_uuid_is_safe() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 11);
        let b = submit(&coordinator, "b", 22);
        let c = submit(&coordinator, "c", 33);
        let call = calls.recv().await.unwrap();
        assert_eq!(
            (call.task.as_str(), call.item, call.switch),
            ("a", 11, false)
        );
        call.respond("inQueueLowPurchaseChance");
        let call = calls.recv().await.unwrap();
        assert_eq!(
            (call.task.as_str(), call.item, call.switch),
            ("b", 22, true)
        );
        call.respond("inQueueLowPurchaseChance");
        let call = calls.recv().await.unwrap();
        assert_eq!(
            (call.task.as_str(), call.item, call.switch),
            ("c", 33, true)
        );
        call.respond("passedQueue");
        c.wait().await.unwrap();
        assert!(calls.try_recv().is_err());
        coordinator.finish("c", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "a");
        assert!(!call.switch, "payment released the server ticket");
        call.respond("passedQueue");
        a.wait().await.unwrap();
        coordinator.finish("a", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        call.respond("passedQueue");
        b.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn normal_chance_defers_next_item_and_payment_failure_keeps_ownership() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 1);
        let b = submit(&coordinator, "b", 2);
        calls.recv().await.unwrap().respond("inQueue");
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "a");
        assert!(!call.switch);
        call.respond("passedQueue");
        a.wait().await.unwrap();
        coordinator.finish("a", false);
        tokio::task::yield_now().await;
        assert!(
            calls.try_recv().is_err(),
            "failed payment must not start another queue"
        );
        coordinator.finish("someone-else", true);
        tokio::task::yield_now().await;
        assert!(calls.try_recv().is_err());
        coordinator.finish("a", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        call.respond("passedQueue");
        b.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn normal_chance_moves_new_candidate_behind_an_already_deferred_item() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 1);
        let b = submit(&coordinator, "b", 2);
        let c = submit(&coordinator, "c", 3);
        calls
            .recv()
            .await
            .unwrap()
            .respond("inQueueLowPurchaseChance");
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        call.respond("inQueue");
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        call.respond("passedQueue");
        b.wait().await.unwrap();
        coordinator.finish("b", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(
            call.task, "a",
            "C must move behind the previously deferred A"
        );
        call.respond("passedQueue");
        a.wait().await.unwrap();
        coordinator.finish("a", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "c");
        call.respond("passedQueue");
        c.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn external_queue_switch_is_validated_and_sold_out_advances_to_next() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 1);
        let b = submit(&coordinator, "b", 2);
        calls.recv().await.unwrap().respond("inQueueInOtherQueue");
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "a");
        assert!(call.switch);
        call.respond("inQueueOos");
        assert!(a.wait().await.unwrap_err().contains("inQueueOos"));
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        assert!(call.switch);
        call.respond("passedQueue");
        b.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn later_wave_never_preempts_an_earlier_low_chance_item() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 1);
        let b = coordinator.submit("b", "same-uuid", 2, "https://www.avito.ru/item", "wave-2");
        calls
            .recv()
            .await
            .unwrap()
            .respond("inQueueLowPurchaseChance");
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "a");
        call.respond("passedQueue");
        a.wait().await.unwrap();
        coordinator.finish("a", true);
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        call.respond("passedQueue");
        b.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn repeated_transport_errors_fail_the_task_but_next_item_explicitly_switches() {
        let (coordinator, mut calls, driver) = harness();
        let a = submit(&coordinator, "a", 1);
        let b = submit(&coordinator, "b", 2);
        for _ in 0..4 {
            let call = calls.recv().await.unwrap();
            assert_eq!(call.task, "a");
            call.reply.send(Err("HTTP 429".into())).unwrap();
        }
        assert!(a.wait().await.unwrap_err().contains("429"));
        let call = calls.recv().await.unwrap();
        assert_eq!(call.task, "b");
        assert!(call.switch);
        call.respond("passedQueue");
        b.wait().await.unwrap();
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn checkout_waits_for_persistent_ownership_and_unknown_status_does_not_authorize_it() {
        let (calls_tx, mut calls) = mpsc::unbounded_channel();
        let (updates_tx, mut updates_rx) = mpsc::unbounded_channel::<QueueUpdate>();
        let (tx, rx) = mpsc::unbounded_channel();
        let coordinator_updates = updates_tx.clone();
        let driver = tokio::spawn(drive(
            FakeTransport(calls_tx),
            rx,
            updates_tx,
            Plan::default(),
        ));
        let coordinator = QueueCoordinator {
            tx,
            updates: coordinator_updates,
        };
        let mut ticket = submit(&coordinator, "a", 1);
        calls.recv().await.unwrap().respond("new-unknown-status");
        assert!(ticket.0.try_recv().is_err());
        calls.recv().await.unwrap().respond("passedQueue");
        let ack = loop {
            let update = updates_rx.recv().await.unwrap();
            if let Some(ack) = update.persisted {
                break ack;
            }
        };
        assert!(ticket.0.try_recv().is_err());
        ack.send(Err("disk full".into())).unwrap();
        assert_eq!(ticket.wait().await.unwrap_err(), "disk full");
        driver.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn order_identity_is_persisted_before_payment_without_consuming_a_queue_slot() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let (updates, mut updates_rx) = mpsc::unbounded_channel();
        let coordinator = QueueCoordinator { tx, updates };
        let save = tokio::spawn(async move {
            coordinator
                .record_order("direct", "purchase-123", 134)
                .await
        });
        let update = updates_rx.recv().await.unwrap();
        assert_eq!(update.task_id, "direct");
        assert_eq!(update.order_number.as_deref(), Some("purchase-123"));
        assert_eq!(update.payment_amount.as_deref(), Some("134 ₽"));
        assert!(
            update.state.is_empty(),
            "a direct purchase must not acquire the queue"
        );
        assert!(!save.is_finished());
        update.persisted.unwrap().send(Ok(())).unwrap();
        save.await.unwrap().unwrap();
    }
}
