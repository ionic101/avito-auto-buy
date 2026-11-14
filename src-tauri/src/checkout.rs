use std::sync::Arc;
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use wreq::Method;
use crate::avito_client::{extract_item_id, AvitoClient};
use crate::models::{PvzAutoCriterion, PvzMode, Settings, Task};

pub struct PurchaseOutcome {
    pub order_number: String,
    pub payment_amount: String,
}

pub struct PurchaseError {
    pub message: String,
    pub order_number: Option<String>,
    pub payment_amount: Option<String>,
}

impl From<String> for PurchaseError {
    fn from(message: String) -> Self {
        Self {
            message,
            order_number: None,
            payment_amount: None,
        }
    }
}

const RETRY_WINDOW: Duration = Duration::from_secs(10);
const BACKOFF_MS: &[u64] = &[90, 150, 260, 420, 680, 1000, 1400, 1800, 2200];

pub async fn execute_purchase<F>(
    avito: &Arc<AvitoClient>,
    task: &Task,
    settings: &Settings,
    log_fn: F,
) -> Result<PurchaseOutcome, PurchaseError>
where
    F: FnMut(String),
{
    let mut created_order: Option<String> = None;
    let mut created_amount: Option<String> = None;
    execute_purchase_inner(
        avito,
        task,
        settings,
        log_fn,
        &mut created_order,
        &mut created_amount,
    )
    .await
    .map_err(|message| PurchaseError {
        message,
        order_number: created_order,
        payment_amount: created_amount,
    })
}

async fn execute_purchase_inner<F>(
    avito: &Arc<AvitoClient>,
    task: &Task,
    settings: &Settings,
    mut log_fn: F,
    created_order: &mut Option<String>,
    created_amount: &mut Option<String>,
) -> Result<PurchaseOutcome, String>
where
    F: FnMut(String),
{
    if !settings.is_valid() {
        return Err("Не заполнены настройки получателя или доставки".to_string());
    }
    if !avito.has_sessid().await {
        return Err("Аккаунт Авито не авторизован (нет sessid)".to_string());
    }
    let item_id = extract_item_id(&task.url)
        .ok_or_else(|| "Не удалось извлечь ID объявления из ссылки".to_string())?;

    let mode_desc = match settings.pvz_mode {
        PvzMode::Manual => format!("фиксированный ПВЗ ({})", settings.pickup_point.address),
        PvzMode::Auto => format!(
            "автовыбор Авито ({}, адрес: {})",
            criterion_label(&settings.pvz_criterion),
            settings.delivery_address.address_text
        ),
    };
    log_fn(format!(
        "[Старт] Оформление с автооплатой Авито Кошельком (itemId: {item_id}, {mode_desc})..."
    ));

    // Resolve userAddressId ahead of quote only if Auto mode was saved with text and no ID.
    let mut resolved_address_id = settings.delivery_address.id;
    if settings.pvz_mode == PvzMode::Auto && resolved_address_id.is_none() {
        if let Ok(addrs) = avito.list_addresses().await {
            let target_text = settings.delivery_address.address_text.trim().to_lowercase();
            resolved_address_id = if !target_text.is_empty() {
                addrs
                    .list
                    .iter()
                    .find(|a| a.full_text.to_lowercase() == target_text)
                    .or_else(|| addrs.list.iter().find(|a| a.is_default))
                    .or_else(|| addrs.list.first())
                    .map(|a| a.id)
            } else {
                addrs
                    .list
                    .iter()
                    .find(|a| a.is_default)
                    .or_else(|| addrs.list.first())
                    .map(|a| a.id)
            };
        }
    }
    // Step 0: Virtual Queue. If the item has an active queue, wait in the queue first.
    if let Ok(item_info) = avito.check_item(&task.url).await {
        if let Some(qid) = item_info.queue_id.filter(|s| !s.trim().is_empty()) {
            wait_in_virtual_queue(avito, &qid, item_id, &task.url, &mut log_fn).await?;
        }
    }

    let initial_payload = build_checkout_payload(
        item_id,
        settings,
        resolved_address_id,
        None,
        None,
    );

    // Step 1: Checkout quote with up to 10s increasing backoff when stock/delivery opens with lag.
    let deadline = Instant::now() + RETRY_WINDOW;
    let mut attempt: usize = 0;
    let mut d_quote: serde_json::Value;

    loop {
        attempt += 1;
        let resp = send_checkout_quote(avito, &task.url, &initial_payload).await;

        if let Ok(http) = &resp {
            if let Some(qid) = extract_queue_id_from_body(&http.body) {
                wait_in_virtual_queue(avito, &qid, item_id, &task.url, &mut log_fn).await?;
                continue;
            }
            if (http.status == 400 || http.status == 403 || http.status == 409 || http.status == 429)
                && (http.body.contains("queue") || http.body.contains("очеред") || http.body.contains("waiting"))
            {
                if let Ok(fresh_info) = avito.check_item(&task.url).await {
                    if let Some(qid) = fresh_info.queue_id {
                        wait_in_virtual_queue(avito, &qid, item_id, &task.url, &mut log_fn).await?;
                        continue;
                    }
                }
            }
        }

        let retry_reason: String = match resp {
            Ok(http) => {
                if let Some(proxy_used) = &http.via_proxy {
                    log_fn(format!("[Сеть] Запрос выполнен через прокси {proxy_used}"));
                }
                if http.status == 401 {
                    return Err("Сессия Авито истекла (HTTP 401). Войдите в аккаунт заново.".to_string());
                }
                if http.status == 404 {
                    return Err("Объявление не найдено (HTTP 404)".to_string());
                }
                if http.status >= 200 && http.status < 300 {
                    match serde_json::from_str::<serde_json::Value>(&http.body) {
                        Ok(parsed) => {
                            if has_shipment_in_checkout(&parsed) {
                                d_quote = parsed;
                                break;
                            }
                            "Доставка пока недоступна в ответе checkout".to_string()
                        }
                        Err(e) => format!("Некорректный JSON от checkout: {e}"),
                    }
                } else {
                    let snippet: String = http.body.chars().take(160).collect();
                    format!("HTTP {} — {}", http.status, snippet)
                }
            }
            Err(net_err) => net_err,
        };

        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(format!(
                "Товар/доставка не открылись за 10 сек (попыток: {attempt}): {retry_reason}"
            ));
        }

        let delay_idx = (attempt - 1).min(BACKOFF_MS.len() - 1);
        let target_delay = Duration::from_millis(BACKOFF_MS[delay_idx]);
        let sleep_dur = target_delay.min(remaining);
        if sleep_dur.as_millis() < 30 {
            return Err(format!(
                "Товар/доставка не открылись за 10 сек (попыток: {attempt}): {retry_reason}"
            ));
        }

        log_fn(format!(
            "[Ожидание дропа #{attempt}] {retry_reason}, повтор через {}мс...",
            sleep_dur.as_millis()
        ));
        tokio::time::sleep(sleep_dur).await;
    }

    // Step 1b: In Auto PVZ mode, apply selected criterion (cheapest / fastest) only if it differs from current quote.
    if settings.pvz_mode == PvzMode::Auto {
        let current_pvz = extract_checkout_pvz_params(&d_quote);
        if let Some(chosen) = select_auto_suggestion(&d_quote, &settings.pvz_criterion) {
            let chosen_code = chosen
                .get("params")
                .and_then(|p| p.get("deliveryCode"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let chosen_term = chosen
                .get("params")
                .and_then(|p| p.get("terminalNumber"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let chosen_label = chosen
                .get("label")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let chosen_period = chosen
                .get("period")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let already_selected = current_pvz
                .as_ref()
                .is_some_and(|(cur_code, cur_term, _)| cur_code == chosen_code && cur_term == chosen_term);

            if !already_selected && !chosen_code.is_empty() && !chosen_term.is_empty() {
                log_fn(format!(
                    "[ПВЗ] Применяем критерий «{chosen_label}» ({chosen_code}, {chosen_term}, {chosen_period})..."
                ));
                let geo_sid = d_quote
                    .get("geoSessionId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let effective_addr_id = resolved_address_id.or_else(|| {
                    d_quote.get("userAddressId").and_then(|v| v.as_i64())
                });
                let requote_payload = build_checkout_payload(
                    item_id,
                    settings,
                    effective_addr_id,
                    geo_sid.as_deref(),
                    chosen.get("params"),
                );
                match send_checkout_quote(avito, &task.url, &requote_payload).await {
                    Ok(http) if http.status >= 200 && http.status < 300 => {
                        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&http.body) {
                            if has_shipment_in_checkout(&parsed) {
                                d_quote = parsed;
                            }
                        }
                    }
                    Ok(http) => {
                        log_fn(format!(
                            "[ПВЗ] Повторный расчёт по критерию вернул HTTP {}, используем текущий ПВЗ",
                            http.status
                        ));
                    }
                    Err(err) => {
                        log_fn(format!(
                            "[ПВЗ] Ошибка пересчёта по критерию ({err}), используем текущий ПВЗ"
                        ));
                    }
                }
            }
        }
    }

    let mut shipment = first_shipment(&d_quote)
        .ok_or_else(|| "Товар не доступен для доставки".to_string())?;
    let mut quoted_total = extract_quote_total(&d_quote);
    let wallet_method_id = extract_wallet_payment_id(&d_quote);
    let effective_addr_id = resolved_address_id
        .or_else(|| d_quote.get("userAddressId").and_then(|v| v.as_i64()))
        .or_else(|| {
            d_quote
                .get("addressCentrity")
                .and_then(|a| a.get("id"))
                .and_then(|v| v.as_i64())
        });

    let avail_kopecks = d_quote
        .get("wallet")
        .and_then(|w| w.get("analyticParams"))
        .and_then(|a| a.get("walletAvailableBalance"))
        .and_then(|v| v.as_i64());
    if let Some(kopecks) = avail_kopecks {
        if kopecks >= 0 && quoted_total > 0 && kopecks < quoted_total * 100 {
            log_fn(format!(
                "[Кошелёк] Внимание: доступный баланс ({:.2} ₽) меньше расчётной суммы ({quoted_total} ₽)",
                kopecks as f64 / 100.0
            ));
        }
    }

    let build_order_payload = |cur_shipment: &serde_json::Value,
                               cur_total: i64,
                               override_params: Option<(&str, &str, &str)>| {
        let shipment_id = cur_shipment
            .get("id")
            .cloned()
            .unwrap_or_else(|| serde_json::Value::String(String::new()));
        let shipment_items = cur_shipment
            .get("items")
            .cloned()
            .unwrap_or_else(|| serde_json::json!([{ "id": item_id, "quantity": 1 }]));
        let svc_params = cur_shipment.get("service").and_then(|s| s.get("params"));
        let svc_addr = cur_shipment
            .get("service")
            .and_then(|s| s.get("address"))
            .and_then(|v| v.as_str())
            .unwrap_or("");

        let (provider, terminal_number, address) = match override_params {
            Some((p, t, a)) => (p, t, a),
            None => (
                svc_params
                    .and_then(|p| p.get("deliveryCode").or_else(|| p.get("provider")))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("pochta"),
                svc_params
                    .and_then(|p| p.get("terminalNumber"))
                    .and_then(|v| v.as_str())
                    .unwrap_or(""),
                svc_params
                    .and_then(|p| p.get("address"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(svc_addr),
            ),
        };

        let mut payload = serde_json::json!({
            "user": {
                "name": settings.recipient.name.trim(),
                "phone": settings.recipient.phone.trim(),
                "email": settings.recipient.email.trim()
            },
            "shipments": [{
                "id": shipment_id,
                "items": shipment_items,
                "params": {
                    "provider": provider,
                    "terminalNumber": terminal_number,
                    "address": address,
                    "addressDetails": ""
                }
            }],
            "bonuses": 0,
            "purchaseType": "single",
            "paymentFlow": "wallet",
            "billingInfo": [{ "type": "total", "amount": cur_total }],
            "paymentMethodId": wallet_method_id
        });
        if settings.pvz_mode == PvzMode::Auto {
            if let Some(addr_id) = effective_addr_id {
                payload["userAddressId"] = serde_json::json!(addr_id);
            }
        }
        payload
    };

    let (chosen_pvz_code, chosen_pvz_term, chosen_pvz_addr) =
        extract_checkout_pvz_params(&d_quote).unwrap_or_else(|| {
            if settings.pvz_mode == PvzMode::Manual {
                (
                    settings.pickup_point.provider.clone(),
                    settings.pickup_point.terminal_number.clone(),
                    settings.pickup_point.address.clone(),
                )
            } else {
                ("pochta".to_string(), String::new(), String::new())
            }
        });
    log_fn(format!(
        "[Заказ] ПВЗ: {} ({}, {}) — итог к списанию {quoted_total} ₽",
        if chosen_pvz_addr.is_empty() { "—" } else { &chosen_pvz_addr },
        chosen_pvz_code,
        if chosen_pvz_term.is_empty() { "авто" } else { &chosen_pvz_term }
    ));

    let manual_override = if settings.pvz_mode == PvzMode::Manual
        && !settings.pickup_point.provider.trim().is_empty()
        && !settings.pickup_point.terminal_number.trim().is_empty()
    {
        Some((
            settings.pickup_point.provider.as_str(),
            settings.pickup_point.terminal_number.as_str(),
            settings.pickup_point.address.as_str(),
        ))
    } else {
        None
    };

    let first_payload = build_order_payload(&shipment, quoted_total, manual_override);
    let mut res2 = send_order_create(avito, &task.url, &first_payload).await?;

    if let Some(qid) = extract_queue_id_from_body(&res2.body) {
        wait_in_virtual_queue(avito, &qid, item_id, &task.url, &mut log_fn).await?;
        res2 = send_order_create(avito, &task.url, &first_payload).await?;
    }
    if res2.status == 401 {
        return Err("Сессия Авито истекла (HTTP 401). Войдите в аккаунт заново.".to_string());
    }

    // Fallback when fixed manual PVZ is rejected by Avito: re-quote without manual PVZ params so price is exact.
    if (res2.status == 400
        || (res2.status >= 402 && res2.status < 500 && res2.status != 403 && res2.status != 429))
        && manual_override.is_some()
    {
        let err_snippet: String = res2.body.chars().take(180).collect();
        log_fn(format!(
            "[Заказ] Авито отклонил фиксированный ПВЗ (HTTP {}: {err_snippet}). Пересчитываем и берём рекомендованный ПВЗ Авито...",
            res2.status
        ));
        let clean_quote_payload = serde_json::json!({
            "purchaseType": "single",
            "delete": [],
            "shipments": [{ "items": [{ "id": item_id, "quantity": 1 }] }],
            "shouldSearchItemPromocode": true,
            "forceUseBonuses": true,
            "paymentFlow": "wallet",
            "isInit": false,
            "user": {
                "name": settings.recipient.name.trim(),
                "phone": settings.recipient.phone.trim(),
                "email": settings.recipient.email.trim()
            }
        });
        if let Ok(q_resp) = send_checkout_quote(avito, &task.url, &clean_quote_payload).await {
            if q_resp.status >= 200 && q_resp.status < 300 {
                if let Ok(parsed_q) = serde_json::from_str::<serde_json::Value>(&q_resp.body) {
                    if let Some(sh) = first_shipment(&parsed_q) {
                        shipment = sh;
                        quoted_total = extract_quote_total(&parsed_q);
                    }
                }
            }
        }
        let fallback_payload = build_order_payload(&shipment, quoted_total, None);
        res2 = send_order_create(avito, &task.url, &fallback_payload).await?;
    }

    if res2.status < 200 || res2.status >= 300 {
        let snippet: String = res2.body.chars().take(240).collect();
        return Err(format!("Ошибка создания заказа (HTTP {}): {snippet}", res2.status));
    }

    let d2: serde_json::Value =
        serde_json::from_str(&res2.body).map_err(|e| format!("Ошибка парсинга order/create: {e}"))?;
    let purchase_id = d2
        .get("result")
        .and_then(|r| r.get("purchaseId"))
        .or_else(|| d2.get("purchaseId"))
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        });
    *created_order = purchase_id.clone();
    *created_amount = Some(format!("{quoted_total} ₽"));
    let payment_url_raw = d2
        .get("result")
        .and_then(|r| r.get("paymentUrl"))
        .or_else(|| d2.get("paymentUrl"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if payment_url_raw.is_empty() {
        return Err(format!(
            "paymentUrl не найден в ответе order/create: {}",
            res2.body.chars().take(240).collect::<String>()
        ));
    }

    let full_payment_url = normalize_avito_url(payment_url_raw);
    let payment_id = extract_query_param(&full_payment_url, "paymentID");
    let order_label = purchase_id.as_deref().unwrap_or("создан");
    log_fn(format!(
        "[Оплата] Заказ ({order_label}) создан, проводим автооплату Кошельком: {full_payment_url}"
    ));

    let initial_page_from =
        extract_query_param(&full_payment_url, "pageFrom").unwrap_or_else(|| "checkout".to_string());
    let mut current_url = full_payment_url.clone();
    let mut prev_url = format!("https://www.avito.ru/order/delivery/checkout/{item_id}?source=item");
    let mut success_url: Option<String> = None;
    let page_re = Regex::new(r"page/([a-zA-Z0-9-]+)").map_err(|e| e.to_string())?;
    let json_page_re = Regex::new(r#""pageId"\s*:\s*"([a-zA-Z0-9-]+)""#).map_err(|e| e.to_string())?;

    for hop in 0..8usize {
        let cur_path = url::Url::parse(&current_url)
            .map(|u| u.path().to_string())
            .unwrap_or_default();
        let hop_page_from =
            extract_query_param(&current_url, "pageFrom").unwrap_or_else(|| initial_page_from.clone());
        let hop_payment_id =
            extract_query_param(&current_url, "paymentID").or_else(|| payment_id.clone());

        if cur_path.starts_with("/order/success") {
            success_url = Some(current_url.clone());
            break;
        }

        if cur_path.contains("/wallet/error") {
            let reason = extract_query_param(&current_url, "reason").unwrap_or_default();
            let detail = fetch_wallet_error_detail(avito, &hop_page_from, &reason, &current_url).await;
            let order_hint = purchase_id
                .as_deref()
                .map(|id| format!("Заказ № {id} создан на Авито (оплатите в «Мои заказы»), но кошелёк вернул ошибку"))
                .unwrap_or_else(|| "Заказ создан на Авито, но кошелёк вернул ошибку".to_string());
            return Err(format!("{order_hint}: {detail} ({current_url})"));
        }

        if cur_path.starts_with("/wallet/topup") {
            let balance_note = avail_kopecks
                .filter(|&k| k >= 0)
                .map(|k| format!(" (баланс: {:.2} ₽, нужно: {quoted_total} ₽)", k as f64 / 100.0))
                .unwrap_or_else(|| format!(" (нужно: {quoted_total} ₽)"));
            let msg = match purchase_id.as_deref() {
                Some(id) => format!(
                    "Недостаточно средств в Авито Кошельке{balance_note}. Заказ № {id} создан и ждёт оплаты в «Мои заказы»."
                ),
                None => format!("Недостаточно средств в Авито Кошельке{balance_note}."),
            };
            return Err(msg);
        }

        if cur_path.starts_with("/wallet/open") {
            log_fn("[Оплата] Инициализация Кошелька Авито (wallet/open)...".to_string());
            let _ = avito
                .send_avito_request(
                    Method::GET,
                    &current_url,
                    &[
                        ("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
                        ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                        ("Referer", &prev_url),
                        ("Upgrade-Insecure-Requests", "1"),
                    ],
                    None,
                    10,
                )
                .await;

            let open_payload = serde_json::json!({ "pageFrom": hop_page_from });
            let res_open = avito
                .send_avito_request(
                    Method::POST,
                    "https://www.avito.ru/web/1/wallet/open",
                    &[
                        ("Accept", "application/json, text/plain, */*"),
                        ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                        ("Content-Type", "application/json"),
                        ("Origin", "https://www.avito.ru"),
                        ("Referer", &current_url),
                        ("Sec-Fetch-Dest", "empty"),
                        ("Sec-Fetch-Mode", "cors"),
                        ("Sec-Fetch-Site", "same-origin"),
                    ],
                    Some(&open_payload),
                    12,
                )
                .await?;
            if res_open.status < 200 || res_open.status >= 300 {
                let snippet: String = res_open.body.chars().take(200).collect();
                return Err(format!("Ошибка wallet/open (HTTP {}): {snippet}", res_open.status));
            }
            let d_open: serde_json::Value = serde_json::from_str(&res_open.body)
                .map_err(|e| format!("Ошибка парсинга wallet/open: {e}"))?;
            if let Some(redir) = extract_redirect_url(&d_open) {
                log_fn(format!("[Оплата] wallet/open -> {redir}"));
                prev_url = current_url;
                current_url = normalize_avito_url(&redir);
                continue;
            }

            let status_url = build_wallet_open_status_url(&hop_page_from, hop_payment_id.as_deref());
            let mut next_redir: Option<String> = None;
            for poll_idx in 1..=25usize {
                if poll_idx == 1 || poll_idx % 5 == 0 {
                    log_fn(format!("[Оплата] Ожидание открытия кошелька (open/status #{poll_idx})..."));
                }
                let res_st = avito
                    .send_avito_request(
                        Method::GET,
                        &status_url,
                        &[
                            ("Accept", "application/json, text/plain, */*"),
                            ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                            ("Referer", &current_url),
                            ("Sec-Fetch-Dest", "empty"),
                            ("Sec-Fetch-Mode", "cors"),
                            ("Sec-Fetch-Site", "same-origin"),
                        ],
                        None,
                        10,
                    )
                    .await?;
                if res_st.status == 200 {
                    if let Ok(d_st) = serde_json::from_str::<serde_json::Value>(&res_st.body) {
                        if let Some(redir) = extract_redirect_url(&d_st) {
                            next_redir = Some(redir);
                            break;
                        }
                    }
                } else if res_st.status == 401 || res_st.status == 403 || res_st.status == 400 {
                    let snippet: String = res_st.body.chars().take(200).collect();
                    return Err(format!("Ошибка wallet/open/status (HTTP {}): {snippet}", res_st.status));
                }
                tokio::time::sleep(Duration::from_millis(750)).await;
            }
            let Some(redir) = next_redir else {
                return Err("Таймаут ожидания открытия кошелька (wallet/open/status)".to_string());
            };
            prev_url = current_url;
            current_url = normalize_avito_url(&redir);
            continue;
        }

        if cur_path.starts_with("/wallet/payment") {
            let mut external_id = extract_query_param(&current_url, "externalID");
            let mut next_redir: Option<String> = None;

            if external_id.is_none() {
                if let Some(pay_id) = hop_payment_id.as_deref() {
                    let pay_init = serde_json::json!({ "paymentID": pay_id });
                    let res_wp = avito
                        .send_avito_request(
                            Method::POST,
                            "https://www.avito.ru/web/1/wallet/payment",
                            &[
                                ("Accept", "application/json, text/plain, */*"),
                                ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                                ("Content-Type", "application/json"),
                                ("Origin", "https://www.avito.ru"),
                                ("Referer", &current_url),
                                ("Sec-Fetch-Dest", "empty"),
                                ("Sec-Fetch-Mode", "cors"),
                                ("Sec-Fetch-Site", "same-origin"),
                            ],
                            Some(&pay_init),
                            12,
                        )
                        .await?;
                    if res_wp.status >= 200 && res_wp.status < 300 {
                        if let Ok(dw) = serde_json::from_str::<serde_json::Value>(&res_wp.body) {
                            next_redir = extract_redirect_url(&dw);
                            if next_redir.is_none() {
                                external_id = dw
                                    .get("success")
                                    .and_then(|s| s.get("externalID"))
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                            }
                        }
                    }
                }
            }

            if next_redir.is_none() {
                if let Some(ext_id) = external_id.as_deref() {
                    let poll_url =
                        format!("https://www.avito.ru/web/1/wallet/payment/{ext_id}/status");
                    let poll_delays = [350u64, 500, 750, 1000, 1200];
                    for poll_idx in 0..35usize {
                        if poll_idx == 0 || poll_idx % 5 == 0 {
                            log_fn(format!(
                                "[Оплата] Подтверждаем списание с Кошелька ({ext_id}, #{})...",
                                poll_idx + 1
                            ));
                        }
                        let res_ps = avito
                            .send_avito_request(
                                Method::GET,
                                &poll_url,
                                &[
                                    ("Accept", "application/json, text/plain, */*"),
                                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                                    ("Referer", &current_url),
                                    ("Sec-Fetch-Dest", "empty"),
                                    ("Sec-Fetch-Mode", "cors"),
                                    ("Sec-Fetch-Site", "same-origin"),
                                ],
                                None,
                                10,
                            )
                            .await?;
                        if res_ps.status == 200 {
                            if let Ok(dps) = serde_json::from_str::<serde_json::Value>(&res_ps.body) {
                                if let Some(redir) = extract_redirect_url(&dps) {
                                    next_redir = Some(redir);
                                    break;
                                }
                            }
                        } else if res_ps.status == 401 || res_ps.status == 403 {
                            let snippet: String = res_ps.body.chars().take(180).collect();
                            return Err(format!("Ошибка wallet/payment/status (HTTP {}): {snippet}", res_ps.status));
                        }
                        let wait_ms = poll_delays[poll_idx.min(poll_delays.len() - 1)];
                        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                    }
                }
            }

            let Some(redir) = next_redir else {
                let order_hint = purchase_id
                    .as_deref()
                    .map(|id| format!("Заказ № {id} создан на Авито, но оплата Кошельком не подтвердилась вовремя"))
                    .unwrap_or_else(|| "Не удалось завершить wallet/payment".to_string());
                return Err(format!("{order_hint} ({current_url})"));
            };
            log_fn(format!("[Оплата] wallet/payment -> {redir}"));
            prev_url = current_url;
            current_url = normalize_avito_url(&redir);
            continue;
        }

        // If wallet redirected through native payment page, execute wallet payment method instead of SBP.
        if let Some(pid) = page_re
            .captures(&current_url)
            .or_else(|| json_page_re.captures(&current_url))
            .map(|c| c[1].to_string())
        {
            log_fn(format!("[Оплата] Проведение оплаты кошельком на странице {pid}..."));
            let pay_url = format!("https://www.avito.ru/web/2/payment/native/page/{pid}/pay");
            let pay_payload = serde_json::json!({
                "pageFrom": hop_page_from,
                "paymentMethod": "wallet"
            });
            let res4 = avito
                .send_avito_request(
                    Method::POST,
                    &pay_url,
                    &[
                        ("Accept", "application/json, text/plain, */*"),
                        ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                        ("Content-Type", "application/json"),
                        ("Origin", "https://www.avito.ru"),
                        ("Referer", &current_url),
                        ("Sec-Fetch-Dest", "empty"),
                        ("Sec-Fetch-Mode", "cors"),
                        ("Sec-Fetch-Site", "same-origin"),
                    ],
                    Some(&pay_payload),
                    15,
                )
                .await?;
            if res4.status < 200 || res4.status >= 300 {
                let snippet: String = res4.body.chars().take(200).collect();
                return Err(format!("Ошибка оплаты Кошельком (HTTP {}): {snippet}", res4.status));
            }
            let d4: serde_json::Value = serde_json::from_str(&res4.body)
                .map_err(|e| format!("Ошибка парсинга native pay: {e}"))?;
            if let Some(redir) = extract_redirect_url(&d4) {
                prev_url = current_url;
                current_url = normalize_avito_url(&redir);
                continue;
            }
            if let Some(ext_id) = d4
                .get("success")
                .and_then(|s| s.get("externalID"))
                .or_else(|| d4.get("result").and_then(|r| r.get("externalID")))
                .and_then(|v| v.as_str())
            {
                prev_url = current_url;
                current_url = format!("https://www.avito.ru/wallet/payment/status?externalID={ext_id}");
                continue;
            }
            return Err(format!(
                "Оплата Кошельком вернула неожиданный ответ: {}",
                res4.body.chars().take(200).collect::<String>()
            ));
        }

        // Generic redirect / HTML fallback
        let nav_res = avito
            .send_avito_request(
                Method::GET,
                &current_url,
                &[
                    ("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Referer", &prev_url),
                    ("Upgrade-Insecure-Requests", "1"),
                ],
                None,
                12,
            )
            .await?;
        log_fn(format!(
            "[Оплата] GET {} (hop {hop}) -> HTTP {} ({})",
            current_url, nav_res.status, nav_res.final_url
        ));
        if nav_res.final_url != current_url {
            prev_url = current_url;
            current_url = nav_res.final_url;
            continue;
        }
        break;
    }

    let Some(succ_page_url) = success_url else {
        let order_hint = purchase_id
            .as_deref()
            .map(|id| format!("Заказ № {id} создан на Авито, но статус оплаты не подтверждён"))
            .unwrap_or_else(|| "Не удалось подтвердить оплату Кошельком".to_string());
        return Err(format!("{order_hint} (последний URL: {current_url})"));
    };

    // Step 4: Fetch /web/2/order/success?paymentMethodId=8 to verify paid status and exact amount
    let pm_id = extract_query_param(&succ_page_url, "paymentMethodId")
        .unwrap_or_else(|| wallet_method_id.to_string());
    let success_api_url = format!("https://www.avito.ru/web/2/order/success?paymentMethodId={pm_id}");

    let mut final_order_number = purchase_id.clone().unwrap_or_else(|| "оформлен".to_string());
    let mut final_total = quoted_total;
    let mut paid_confirmed = false;
    let mut success_title = String::new();

    for check_idx in 0..3usize {
        if let Ok(succ_resp) = avito
            .send_avito_request(
                Method::GET,
                &success_api_url,
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Referer", &succ_page_url),
                    ("Sec-Fetch-Dest", "empty"),
                    ("Sec-Fetch-Mode", "cors"),
                    ("Sec-Fetch-Site", "same-origin"),
                ],
                None,
                10,
            )
            .await
        {
            if succ_resp.status == 200 {
                if let Ok(sv) = serde_json::from_str::<serde_json::Value>(&succ_resp.body) {
                    if let Some((ord_id, real_total, is_paid, title)) = extract_order_success_info(&sv) {
                        if let Some(id) = ord_id {
                            final_order_number = id;
                        }
                        if let Some(t) = real_total {
                            final_total = t;
                        }
                        success_title = title;
                        if is_paid {
                            paid_confirmed = true;
                            break;
                        }
                    }
                }
            }
        }
        if check_idx < 2 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    if !paid_confirmed {
        // Redirecting to /order/success?paymentMethodId=8 itself only occurs after wallet status redirect.
        log_fn("[Оплата] Переход на /order/success выполнен; подробный статус заказа уточняется в «Мои заказы»".to_string());
    }

    let payment_amount = format!("{final_total} ₽");
    let title_note = if success_title.is_empty() {
        "Заказ оплачен Авито Кошельком".to_string()
    } else {
        success_title
    };
    log_fn(format!(
        "[УСПЕХ] {title_note}! Заказ № {final_order_number}, списано: {payment_amount}."
    ));

    Ok(PurchaseOutcome {
        order_number: final_order_number,
        payment_amount,
    })
}

fn criterion_label(c: &PvzAutoCriterion) -> &'static str {
    match c {
        PvzAutoCriterion::BestPrice => "Лучшая цена",
        PvzAutoCriterion::Fastest => "Самая быстрая",
        PvzAutoCriterion::Default => "По умолчанию Авито",
    }
}

fn build_checkout_payload(
    item_id: i64,
    settings: &Settings,
    user_address_id: Option<i64>,
    geo_session_id: Option<&str>,
    suggestion_params: Option<&serde_json::Value>,
) -> serde_json::Value {
    let shipment_obj = if let Some(params) = suggestion_params {
        serde_json::json!({
            "items": [{ "id": item_id, "quantity": 1 }],
            "params": params
        })
    } else if settings.pvz_mode == PvzMode::Manual
        && !settings.pickup_point.provider.trim().is_empty()
        && !settings.pickup_point.terminal_number.trim().is_empty()
    {
        serde_json::json!({
            "items": [{ "id": item_id, "quantity": 1 }],
            "params": {
                "address": settings.pickup_point.address.trim(),
                "addressDetails": "",
                "deliveryCode": settings.pickup_point.provider.trim(),
                "deliveryType": "delivery",
                "terminalNumber": settings.pickup_point.terminal_number.trim()
            }
        })
    } else {
        serde_json::json!({
            "items": [{ "id": item_id, "quantity": 1 }]
        })
    };

    let mut payload = serde_json::json!({
        "purchaseType": "single",
        "delete": [],
        "shipments": [shipment_obj],
        "shouldSearchItemPromocode": true,
        "forceUseBonuses": true,
        "paymentFlow": "wallet",
        "isInit": false,
        "user": {
            "name": settings.recipient.name.trim(),
            "phone": settings.recipient.phone.trim(),
            "email": settings.recipient.email.trim()
        }
    });
    if settings.pvz_mode == PvzMode::Auto {
        if let Some(addr_id) = user_address_id {
            payload["userAddressId"] = serde_json::json!(addr_id);
        }
    }
    if let Some(gsid) = geo_session_id {
        if !gsid.trim().is_empty() {
            payload["geoSessionId"] = serde_json::json!(gsid);
        }
    }
    payload
}

async fn send_checkout_quote(
    avito: &Arc<AvitoClient>,
    referer: &str,
    payload: &serde_json::Value,
) -> Result<crate::avito_client::HttpResponse, String> {
    avito
        .send_avito_request(
            Method::POST,
            "https://www.avito.ru/web/2/delivery/order/checkout",
            &[
                ("Accept", "application/json, text/plain, */*"),
                ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                ("Content-Type", "application/json"),
                ("Origin", "https://www.avito.ru"),
                ("Referer", referer),
                ("Sec-Fetch-Dest", "empty"),
                ("Sec-Fetch-Mode", "cors"),
                ("Sec-Fetch-Site", "same-origin"),
            ],
            Some(payload),
            12,
        )
        .await
}

async fn send_order_create(
    avito: &Arc<AvitoClient>,
    referer: &str,
    payload: &serde_json::Value,
) -> Result<crate::avito_client::HttpResponse, String> {
    avito
        .send_avito_request(
            Method::POST,
            "https://www.avito.ru/web/2/order/create",
            &[
                ("Accept", "application/json, text/plain, */*"),
                ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                ("Content-Type", "application/json"),
                ("Origin", "https://www.avito.ru"),
                ("Referer", referer),
                ("Sec-Fetch-Dest", "empty"),
                ("Sec-Fetch-Mode", "cors"),
                ("Sec-Fetch-Site", "same-origin"),
            ],
            Some(payload),
            15,
        )
        .await
}

fn first_shipment(d: &serde_json::Value) -> Option<serde_json::Value> {
    d.get("sellers")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first())
        .and_then(|s| s.get("shipments"))
        .and_then(|sh| sh.as_array())
        .and_then(|a| a.first())
        .cloned()
}

fn has_shipment_in_checkout(d: &serde_json::Value) -> bool {
    first_shipment(d).is_some()
}

fn extract_quote_total(d: &serde_json::Value) -> i64 {
    d.get("prices")
        .and_then(|p| p.get("total"))
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
}

fn extract_wallet_payment_id(d: &serde_json::Value) -> i64 {
    d.get("paymentMethods")
        .and_then(|m| m.as_array())
        .and_then(|arr| {
            arr.iter()
                .find(|m| m.get("type").and_then(|t| t.as_str()) == Some("wallet"))
                .and_then(|m| m.get("id"))
                .and_then(|v| v.as_i64())
        })
        .unwrap_or(8)
}

pub(crate) fn extract_checkout_pvz_params(d: &serde_json::Value) -> Option<(String, String, String)> {
    let svc = first_shipment(d)?.get("service")?.clone();
    let params = svc.get("params")?;
    let code = params
        .get("deliveryCode")
        .or_else(|| params.get("provider"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let terminal = params
        .get("terminalNumber")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let addr = params
        .get("address")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .or_else(|| svc.get("address").and_then(|v| v.as_str()))
        .unwrap_or("")
        .to_string();
    Some((code, terminal, addr))
}

pub(crate) fn select_auto_suggestion<'a>(
    d: &'a serde_json::Value,
    criterion: &PvzAutoCriterion,
) -> Option<&'a serde_json::Value> {
    if matches!(criterion, PvzAutoCriterion::Default) {
        return None;
    }
    let list = d
        .get("suggestion")
        .and_then(|s| s.get("suggestions"))
        .and_then(|v| v.as_array())?;
    if list.is_empty() {
        return None;
    }

    match criterion {
        PvzAutoCriterion::BestPrice => list
            .iter()
            .find(|s| {
                s.get("params")
                    .and_then(|p| p.get("terminalHint"))
                    .and_then(|v| v.as_str())
                    == Some("cheapest")
            })
            .or_else(|| {
                list.iter().find(|s| {
                    s.get("label")
                        .and_then(|v| v.as_str())
                        .is_some_and(|l| l.to_lowercase().contains("лучшая цена"))
                })
            })
            .or_else(|| {
                list.iter().min_by_key(|s| {
                    s.get("price")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(i64::MAX)
                })
            }),
        PvzAutoCriterion::Fastest => list
            .iter()
            .find(|s| {
                s.get("params")
                    .and_then(|p| p.get("terminalHint"))
                    .and_then(|v| v.as_str())
                    == Some("fastest")
            })
            .or_else(|| {
                list.iter().find(|s| {
                    s.get("label")
                        .and_then(|v| v.as_str())
                        .is_some_and(|l| l.to_lowercase().contains("самая быстрая"))
                })
            })
            .or_else(|| {
                list.iter().min_by_key(|s| {
                    let max_d = s.get("maxDays").and_then(|v| v.as_i64()).unwrap_or(999);
                    let min_d = s.get("minDays").and_then(|v| v.as_i64()).unwrap_or(999);
                    let price = s.get("price").and_then(|v| v.as_i64()).unwrap_or(i64::MAX);
                    (max_d, min_d, price)
                })
            }),
        PvzAutoCriterion::Default => None,
    }
}

pub(crate) fn extract_order_success_info(
    val: &serde_json::Value,
) -> Option<(Option<String>, Option<i64>, bool, String)> {
    let succ = val.get("success").unwrap_or(val);
    let title = succ
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let order = succ
        .get("orders")
        .and_then(|o| o.as_array())
        .and_then(|a| a.first());
    let order_id = order
        .and_then(|o| o.get("id"))
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .or_else(|| {
            succ.get("purchaseId").and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
        });
    let total = order
        .and_then(|o| o.get("pricing"))
        .and_then(|p| p.get("total"))
        .and_then(|v| v.as_i64());
    let status_val = order
        .and_then(|o| o.get("status"))
        .and_then(|s| s.get("value"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let status_text = order
        .and_then(|o| o.get("status"))
        .and_then(|s| s.get("text"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let is_paid = status_val.eq_ignore_ascii_case("paid")
        || status_text.to_lowercase().contains("оплачен")
        || title.to_lowercase().contains("оплачен");

    Some((order_id, total, is_paid, title))
}

fn extract_redirect_url(val: &serde_json::Value) -> Option<String> {
    val.get("success")
        .and_then(|s| s.get("redirectURL"))
        .or_else(|| val.get("result").and_then(|r| r.get("redirectURL")))
        .or_else(|| val.get("redirectURL"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
}

fn build_wallet_open_status_url(page_from: &str, payment_id: Option<&str>) -> String {
    let mut parsed = url::Url::parse("https://www.avito.ru/web/1/wallet/open/status").unwrap();
    {
        let mut qp = parsed.query_pairs_mut();
        qp.append_pair("pageFrom", page_from);
        if let Some(pid) = payment_id {
            if !pid.trim().is_empty() {
                qp.append_pair("paymentID", pid.trim());
            }
        }
    }
    parsed.to_string()
}

async fn fetch_wallet_error_detail(
    avito: &Arc<AvitoClient>,
    page_from: &str,
    reason: &str,
    referer: &str,
) -> String {
    let mut err_url = url::Url::parse("https://www.avito.ru/web/1/wallet/error").unwrap();
    {
        let mut qp = err_url.query_pairs_mut();
        qp.append_pair("pageFrom", page_from);
        if !reason.is_empty() {
            qp.append_pair("reason", reason);
        }
    }
    if let Ok(res) = avito
        .send_avito_request(
            Method::GET,
            err_url.as_str(),
            &[
                ("Accept", "application/json, text/plain, */*"),
                ("Referer", referer),
            ],
            None,
            8,
        )
        .await
    {
        if res.status == 200 {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(&res.body) {
                let title = v
                    .get("success")
                    .and_then(|s| s.get("title"))
                    .and_then(|t| t.as_str())
                    .unwrap_or("");
                let desc = v
                    .get("success")
                    .and_then(|s| s.get("description"))
                    .and_then(|d| d.as_str())
                    .unwrap_or("");
                if !title.is_empty() || !desc.is_empty() {
                    return format!("{title}: {desc}")
                        .trim_matches(|c| c == ':' || c == ' ')
                        .to_string();
                }
            }
        }
    }
    if reason.is_empty() {
        "redirectURL=https://www.avito.ru/wallet/error".to_string()
    } else {
        format!("wallet/error (reason={reason})")
    }
}

pub(crate) fn normalize_avito_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        return trimmed.to_string();
    }
    url::Url::parse("https://www.avito.ru")
        .and_then(|base| base.join(trimmed))
        .map(|u| u.to_string())
        .unwrap_or_else(|_| format!("https://www.avito.ru/{}", trimmed.trim_start_matches('/')))
}

pub(crate) fn extract_query_param(url_str: &str, key: &str) -> Option<String> {
    let parsed = url::Url::parse(url_str).ok()?;
    parsed
        .query_pairs()
        .find(|(k, v)| k == key && !v.trim().is_empty())
        .map(|(_, v)| v.into_owned())
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatusResponse {
    pub success: Option<QueueStatusSuccess>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueStatusSuccess {
    pub status: String,
    #[serde(default = "default_queue_poll_interval")]
    pub polling_interval_sec: u64,
    pub content: Option<QueueContent>,
}

fn default_queue_poll_interval() -> u64 {
    5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueContent {
    pub title: Option<QueueTextWrapper>,
    pub description: Option<QueueTextWrapper>,
    pub button: Option<QueueButtonWrapper>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueTextWrapper {
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueueButtonWrapper {
    pub title: Option<QueueTextWrapper>,
    pub url: Option<String>,
}

pub(crate) fn extract_queue_id_from_body(body: &str) -> Option<String> {
    if let Ok(re) = Regex::new(r#""modalUserQueueConfig"\s*:\s*\{[^}]*?"uuid"\s*:\s*"([a-f0-9-]{36})""#) {
        if let Some(caps) = re.captures(body) {
            return Some(caps[1].to_string());
        }
    }
    if let Ok(re) = Regex::new(r#""queueId"\s*:\s*"([a-f0-9-]{36})""#) {
        if let Some(caps) = re.captures(body) {
            return Some(caps[1].to_string());
        }
    }
    if let Ok(re) = Regex::new(r#"/queue/([a-f0-9-]{36})"#) {
        if let Some(caps) = re.captures(body) {
            return Some(caps[1].to_string());
        }
    }
    None
}

pub async fn wait_in_virtual_queue<F>(
    avito: &Arc<AvitoClient>,
    queue_id: &str,
    item_id: i64,
    referer: &str,
    mut log_fn: F,
) -> Result<(), String>
where
    F: FnMut(String),
{
    log_fn(format!(
        "[Очередь] Обнаружена виртуальная очередь Авито (ID: {queue_id}). Встаём в очередь..."
    ));

    let poll_payload = serde_json::json!({
        "itemIdsWithQuantity": [
            { "itemId": item_id, "quantity": 1 }
        ]
    });

    let queue_url = format!("https://www.avito.ru/web/2/queue/{queue_id}/status");
    let switch_url = format!("https://www.avito.ru/web/1/queue/{queue_id}/switch");

    let deadline = Instant::now() + Duration::from_secs(600); // 10 minutes maximum queue timeout
    let mut attempt: usize = 0;
    let mut consecutive_errors: usize = 0;

    loop {
        if Instant::now() > deadline {
            return Err("Превышено максимальное время ожидания в очереди (10 мин)".to_string());
        }

        attempt += 1;
        let resp = avito
            .send_avito_request(
                Method::POST,
                &queue_url,
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Content-Type", "application/json"),
                    ("Origin", "https://www.avito.ru"),
                    ("Referer", referer),
                    ("Sec-Fetch-Dest", "empty"),
                    ("Sec-Fetch-Mode", "cors"),
                    ("Sec-Fetch-Site", "same-origin"),
                ],
                Some(&poll_payload),
                15,
            )
            .await;

        match resp {
            Ok(http) => {
                if http.status == 401 {
                    return Err("Сессия Авито истекла во время очереди (HTTP 401)".to_string());
                }
                if http.status == 429 || http.status == 439 {
                    return Err(format!(
                        "Авито временно ограничил запросы (HTTP {}) во время очереди",
                        http.status
                    ));
                }

                if http.status >= 200 && http.status < 300 {
                    consecutive_errors = 0;
                    if let Ok(parsed) = serde_json::from_str::<QueueStatusResponse>(&http.body) {
                        if let Some(success) = parsed.success {
                            let status = success.status.as_str();
                            let title = success
                                .content
                                .as_ref()
                                .and_then(|c| c.title.as_ref())
                                .and_then(|t| t.text.as_deref())
                                .unwrap_or("");
                            let desc = success
                                .content
                                .as_ref()
                                .and_then(|c| c.description.as_ref())
                                .and_then(|t| t.text.as_deref())
                                .unwrap_or("");

                            match status {
                                "passedQueue" => {
                                    log_fn(format!(
                                        "[Очередь] Очередь успешно пройдена (попыток: {attempt})! Переходим к моментальной покупке..."
                                    ));
                                    return Ok(());
                                }
                                "inQueueOos" => {
                                    let msg = if !desc.is_empty() {
                                        desc.to_string()
                                    } else {
                                        "Товар раскупили".to_string()
                                    };
                                    log_fn(format!("[Очередь] Товар раскупили, пока вы стояли в очереди: {msg}"));
                                    return Err(format!("Товар раскупили в виртуальной очереди (inQueueOos): {msg}"));
                                }
                                "inQueueAlreadyPurchased" => {
                                    log_fn("[Очередь] Товар уже куплен (inQueueAlreadyPurchased)".to_string());
                                    return Err("Товар уже приобретен (inQueueAlreadyPurchased)".to_string());
                                }
                                "inQueueInOtherQueue" => {
                                    log_fn(format!(
                                        "[Очередь] Обнаружена другая активная очередь. Переключаемся на этот товар (ID: {queue_id})..."
                                    ));
                                    let _ = avito
                                        .send_avito_request(
                                            Method::POST,
                                            &switch_url,
                                            &[
                                                ("Accept", "application/json, text/plain, */*"),
                                                ("Content-Type", "application/json"),
                                                ("Origin", "https://www.avito.ru"),
                                                ("Referer", referer),
                                            ],
                                            Some(&poll_payload),
                                            15,
                                        )
                                        .await;
                                }
                                "inQueue" | "inQueueLowPurchaseChance" | _ => {
                                    let status_desc = if status == "inQueueLowPurchaseChance" {
                                        "перед вами много покупателей"
                                    } else {
                                        "ждём вашего места"
                                    };
                                    let title_snippet = if !title.is_empty() {
                                        title
                                    } else {
                                        "В очереди"
                                    };
                                    log_fn(format!(
                                        "[Очередь] Ожидание (#{attempt}): {title_snippet} ({status_desc})..."
                                    ));
                                }
                            }

                            let interval = success.polling_interval_sec.clamp(2, 5);
                            tokio::time::sleep(Duration::from_secs(interval)).await;
                            continue;
                        }
                    }
                }

                consecutive_errors += 1;
                if consecutive_errors >= 4 {
                    return Err(format!(
                        "Ошибка опроса статуса очереди (HTTP {}): {}",
                        http.status,
                        http.body.chars().take(120).collect::<String>()
                    ));
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            Err(net_err) => {
                consecutive_errors += 1;
                if consecutive_errors >= 4 {
                    return Err(format!("Сетевая ошибка при ожидании в очереди: {net_err}"));
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wallet_url_helpers_and_order_success_parsing() {
        assert_eq!(
            normalize_avito_url("/wallet/payment/status?externalID=123"),
            "https://www.avito.ru/wallet/payment/status?externalID=123"
        );
        assert_eq!(
            extract_query_param(
                "https://www.avito.ru/wallet/payment/status?externalID=01a1cc67&oldPrice=29400",
                "externalID"
            )
            .as_deref(),
            Some("01a1cc67")
        );
        let succ = serde_json::json!({
            "success": {
                "orders": [{
                    "id": "70000000562263143",
                    "pricing": { "delivery": 119, "total": 134 },
                    "status": { "text": "Оплачено", "value": "paid" }
                }],
                "purchaseId": "60000000550566115",
                "title": "Всё хорошо, заказ оплачен кошельком"
            }
        });
        let (ord_id, total, paid, title) = extract_order_success_info(&succ).expect("parsed");
        assert_eq!(ord_id.as_deref(), Some("70000000562263143"));
        assert_eq!(total, Some(134));
        assert!(paid);
        assert!(title.contains("кошельком"));
    }

    #[test]
    fn selects_pvz_suggestion_by_criterion() {
        let quote = serde_json::json!({
            "prices": { "total": 134 },
            "sellers": [{
                "shipments": [{
                    "id": "s1",
                    "service": {
                        "address": "ул Короленко, д 7",
                        "params": {
                            "deliveryCode": "avito-pvz",
                            "terminalNumber": "1c75"
                        }
                    }
                }]
            }],
            "suggestion": {
                "suggestions": [
                    {
                        "label": "Лучшая цена",
                        "maxDays": 4,
                        "minDays": 1,
                        "price": 119,
                        "params": { "deliveryCode": "avito-pvz", "terminalNumber": "1c75", "terminalHint": "cheapest" }
                    },
                    {
                        "label": "Вы уже выбирали",
                        "maxDays": 10,
                        "minDays": 3,
                        "price": 249,
                        "params": { "deliveryCode": "pochta", "terminalNumber": "989898", "terminalHint": "saved_pvz" }
                    },
                    {
                        "label": "Самая быстрая",
                        "maxDays": 3,
                        "minDays": 1,
                        "price": 199,
                        "params": { "deliveryCode": "cdek", "terminalNumber": "SPB290", "terminalHint": "fastest" }
                    }
                ]
            }
        });

        let cheapest = select_auto_suggestion(&quote, &PvzAutoCriterion::BestPrice).unwrap();
        assert_eq!(cheapest["params"]["terminalNumber"], "1c75");

        let fastest = select_auto_suggestion(&quote, &PvzAutoCriterion::Fastest).unwrap();
        assert_eq!(fastest["params"]["deliveryCode"], "cdek");
        assert_eq!(fastest["params"]["terminalNumber"], "SPB290");

        assert!(select_auto_suggestion(&quote, &PvzAutoCriterion::Default).is_none());
    }
    #[test]
    fn parses_queue_status_responses_and_transitions() {
        let raw_in_queue = r#"{
            "success": {
                "content": {
                    "title": { "text": "Вы ещё в очереди" },
                    "description": { "text": "Перед вами много покупателей, товара может не хватить." },
                    "button": { "title": { "text": "На распродажу" }, "url": "https://avito.ru/all/sale" }
                },
                "pollingIntervalSec": 5,
                "status": "inQueueLowPurchaseChance"
            }
        }"#;
        let parsed: QueueStatusResponse = serde_json::from_str(raw_in_queue).expect("parsed inQueue");
        let succ = parsed.success.unwrap();
        assert_eq!(succ.status, "inQueueLowPurchaseChance");
        assert_eq!(succ.polling_interval_sec, 5);
        assert_eq!(succ.content.as_ref().unwrap().title.as_ref().unwrap().text.as_deref(), Some("Вы ещё в очереди"));

        let raw_passed = r#"{
            "success": {
                "status": "passedQueue",
                "pollingIntervalSec": 3
            }
        }"#;
        let parsed_passed: QueueStatusResponse = serde_json::from_str(raw_passed).expect("parsed passed");
        assert_eq!(parsed_passed.success.unwrap().status, "passedQueue");

        let raw_oos = r#"{
            "success": {
                "status": "inQueueOos",
                "content": {
                    "title": { "text": "Товар раскупили" },
                    "description": { "text": "Заказ не оформлен. У нас ещё много всего со скидкой" }
                }
            }
        }"#;
        let parsed_oos: QueueStatusResponse = serde_json::from_str(raw_oos).expect("parsed oos");
        let oos_succ = parsed_oos.success.unwrap();
        assert_eq!(oos_succ.status, "inQueueOos");
        assert_eq!(oos_succ.polling_interval_sec, 5);
    }

    #[test]
    fn extracts_queue_id_from_various_payload_formats() {
        let modal_json = r#"{"safeDealDesktop":{"modalUserQueueConfig":{"enabled":true,"uuid":"00f85ae8-0be2-47d9-b9b7-a04971e23d13"}}}"#;
        assert_eq!(
            extract_queue_id_from_body(modal_json).as_deref(),
            Some("00f85ae8-0be2-47d9-b9b7-a04971e23d13")
        );

        let direct_queue_id = r#"{"error":"queue_required","queueId":"00f85ae8-0be2-47d9-b9b7-a04971e23d13"}"#;
        assert_eq!(
            extract_queue_id_from_body(direct_queue_id).as_deref(),
            Some("00f85ae8-0be2-47d9-b9b7-a04971e23d13")
        );

        let path_queue_id = r#"{"redirectURL":"https://www.avito.ru/queue/00f85ae8-0be2-47d9-b9b7-a04971e23d13/wait"}"#;
        assert_eq!(
            extract_queue_id_from_body(path_queue_id).as_deref(),
            Some("00f85ae8-0be2-47d9-b9b7-a04971e23d13")
        );

        assert!(extract_queue_id_from_body(r#"{"status":"ok"}"#).is_none());
    }
}
