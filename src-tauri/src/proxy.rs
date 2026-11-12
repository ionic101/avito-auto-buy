use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use chrono::Utc;
use futures::stream::{self, StreamExt};
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use wreq::{Client, Proxy};
use wreq_util::Emulation;

use crate::models::{PersistedProxyState, ProxyEntry, ProxyMode, ProxyStats};
use crate::storage::Storage;

const CUSTOM_CHECK_CONCURRENCY: usize = 64;
const PROXY_CACHE_TTL_MINUTES: i64 = 20;

struct Inner {
    mode: ProxyMode,
    custom_proxies: Vec<String>,
    working_proxies: Vec<ProxyEntry>,
    total_found: usize,
    failed_count: usize,
    last_checked_at: Option<String>,
    last_error: Option<String>,
    proxy_cooldowns: HashMap<String, Instant>,
    direct_cooldown_until: Option<Instant>,
    rr_cursor: usize,
}

pub struct ProxyManager {
    inner: RwLock<Inner>,
    checking: AtomicBool,
    live_working: AtomicUsize,
    live_failed: AtomicUsize,
    live_sample: tokio::sync::Mutex<Vec<ProxyEntry>>,
    storage: Arc<Storage>,
    app: AppHandle,
}

impl ProxyManager {
    pub fn new(app: AppHandle, storage: Arc<Storage>) -> Arc<Self> {
        let persisted = storage.load_proxy_state();
        let expanded = expand_proxy_list(&persisted.custom_proxies, Some("http"));
        let expanded_set: HashSet<&str> = expanded.iter().map(String::as_str).collect();
        let working_proxies: Vec<ProxyEntry> = persisted
            .working_proxies
            .into_iter()
            .filter(|p| p.is_custom && expanded_set.contains(p.url.as_str()))
            .collect();
        let (total_found, failed_count, last_checked_at) = if expanded.is_empty() {
            (0, 0, None)
        } else {
            (
                expanded.len(),
                persisted.failed_count.min(expanded.len()),
                persisted.last_checked_at,
            )
        };
        let inner = Inner {
            mode: persisted.mode,
            custom_proxies: persisted.custom_proxies,
            working_proxies,
            total_found,
            failed_count,
            last_checked_at,
            last_error: None,
            proxy_cooldowns: HashMap::new(),
            direct_cooldown_until: None,
            rr_cursor: 0,
        };
        Arc::new(Self {
            inner: RwLock::new(inner),
            checking: AtomicBool::new(false),
            live_working: AtomicUsize::new(0),
            live_failed: AtomicUsize::new(0),
            live_sample: tokio::sync::Mutex::new(Vec::new()),
            storage,
            app,
        })
    }

    pub async fn stats(&self) -> ProxyStats {
        let checking = self.checking.load(Ordering::SeqCst);
        let (mode, total_found, guard_working_count, guard_failed_count, last_checked_at, custom_proxies, guard_working_sample, last_error) = {
            let guard = self.inner.read().await;
            (
                guard.mode.clone(),
                guard.total_found,
                guard.working_proxies.len(),
                guard.failed_count,
                guard.last_checked_at.clone(),
                guard.custom_proxies.clone(),
                guard.working_proxies.iter().take(40).cloned().collect::<Vec<_>>(),
                guard.last_error.clone(),
            )
        };
        let (working_count, failed_count, working_proxies) = if checking {
            let sample = self.live_sample.lock().await.iter().take(40).cloned().collect();
            (
                self.live_working.load(Ordering::SeqCst),
                self.live_failed.load(Ordering::SeqCst),
                sample,
            )
        } else {
            (guard_working_count, guard_failed_count, guard_working_sample)
        };
        ProxyStats {
            mode,
            total_found,
            working_count,
            failed_count,
            checking,
            last_checked_at,
            custom_proxies,
            working_proxies,
            last_error,
        }
    }

    async fn persist_and_emit(&self) {
        let (persisted, stats) = {
            let guard = self.inner.read().await;
            let persisted = PersistedProxyState {
                mode: guard.mode.clone(),
                custom_proxies: guard.custom_proxies.clone(),
                working_proxies: guard.working_proxies.clone(),
                total_found: guard.total_found,
                failed_count: guard.failed_count,
                last_checked_at: guard.last_checked_at.clone(),
            };
            let stats = ProxyStats {
                mode: guard.mode.clone(),
                total_found: guard.total_found,
                working_count: guard.working_proxies.len(),
                failed_count: guard.failed_count,
                checking: self.checking.load(Ordering::SeqCst),
                last_checked_at: guard.last_checked_at.clone(),
                custom_proxies: guard.custom_proxies.clone(),
                working_proxies: guard.working_proxies.iter().take(40).cloned().collect(),
                last_error: guard.last_error.clone(),
            };
            (persisted, stats)
        };
        if let Err(err) = self.storage.save_proxy_state(&persisted) {
            log::warn!("[proxy] save error: {err}");
        }
        let _ = self.app.emit("proxy-stats-updated", &stats);
    }

    pub async fn update_config(&self, mode: ProxyMode, custom_raw: Vec<String>) -> ProxyStats {
        let mut normalized_specs = Vec::new();
        let mut spec_seen = HashSet::new();
        for line in custom_raw {
            if let Some(spec) = normalize_proxy_spec_line(&line, Some("http")) {
                if spec_seen.insert(spec.clone()) {
                    normalized_specs.push(spec);
                }
            }
        }
        let expanded = expand_proxy_list(&normalized_specs, Some("http"));
        let expanded_set: HashSet<&str> = expanded.iter().map(String::as_str).collect();
        {
            let mut guard = self.inner.write().await;
            guard.mode = mode;
            guard.custom_proxies = normalized_specs;
            if expanded.is_empty() {
                guard.working_proxies.clear();
                guard.proxy_cooldowns.clear();
                guard.total_found = 0;
                guard.failed_count = 0;
                guard.last_checked_at = None;
                guard.last_error = None;
            } else {
                guard
                    .working_proxies
                    .retain(|p| p.is_custom && expanded_set.contains(p.url.as_str()));
                guard.total_found = expanded.len();
                guard.failed_count = 0;
                guard.last_error = None;
            }
        }
        self.persist_and_emit().await;
        self.stats().await
    }

    pub async fn clear_cache(&self) {
        {
            let mut guard = self.inner.write().await;
            guard.working_proxies.clear();
            guard.failed_count = 0;
            guard.last_checked_at = None;
            guard.last_error = None;
            guard.proxy_cooldowns.clear();
            guard.direct_cooldown_until = None;
            guard.rr_cursor = 0;
        }
        self.persist_and_emit().await;
    }

    pub async fn wipe_all(&self) {
        let stats = {
            let mut guard = self.inner.write().await;
            guard.mode = ProxyMode::DirectOnly;
            guard.custom_proxies.clear();
            guard.working_proxies.clear();
            guard.total_found = 0;
            guard.failed_count = 0;
            guard.last_checked_at = None;
            guard.last_error = None;
            guard.proxy_cooldowns.clear();
            guard.direct_cooldown_until = None;
            guard.rr_cursor = 0;
            ProxyStats {
                mode: guard.mode.clone(),
                checking: self.checking.load(Ordering::SeqCst),
                total_found: 0,
                working_count: 0,
                failed_count: 0,
                last_checked_at: None,
                custom_proxies: Vec::new(),
                working_proxies: Vec::new(),
                last_error: None,
            }
        };
        let _ = std::fs::remove_file(self.storage.proxy_state_path());
        let _ = self.app.emit("proxy-stats-updated", &stats);
    }

    pub async fn mode(&self) -> ProxyMode {
        self.inner.read().await.mode.clone()
    }

    pub async fn is_direct_cooled_down(&self) -> bool {
        let guard = self.inner.read().await;
        if let Some(until) = guard.direct_cooldown_until {
            Instant::now() < until
        } else {
            false
        }
    }

    pub async fn mark_direct_rate_limited(&self, duration: Duration) {
        let mut guard = self.inner.write().await;
        guard.direct_cooldown_until = Some(Instant::now() + duration);
    }

    pub async fn mark_proxy_failed(&self, proxy_url: &str) {
        let mut guard = self.inner.write().await;
        guard
            .proxy_cooldowns
            .insert(proxy_url.to_string(), Instant::now() + Duration::from_secs(120));
    }

    pub async fn pick_proxies(&self, max_count: usize) -> Vec<ProxyEntry> {
        let mut guard = self.inner.write().await;
        let now = Instant::now();
        guard.proxy_cooldowns.retain(|_, until| *until > now);
        let eligible: Vec<ProxyEntry> = guard
            .working_proxies
            .iter()
            .filter(|p| !guard.proxy_cooldowns.contains_key(&p.url))
            .cloned()
            .collect();
        if eligible.is_empty() {
            return Vec::new();
        }
        let start = guard.rr_cursor % eligible.len();
        guard.rr_cursor = guard.rr_cursor.wrapping_add(1);
        let mut out = Vec::with_capacity(max_count.min(eligible.len()));
        for offset in 0..max_count.min(eligible.len()) {
            out.push(eligible[(start + offset) % eligible.len()].clone());
        }
        out
    }

    pub async fn needs_initial_refresh(&self) -> bool {
        let guard = self.inner.read().await;
        if guard.custom_proxies.is_empty() {
            return false;
        }
        is_proxy_cache_stale(
            guard.working_proxies.is_empty(),
            guard.last_checked_at.as_deref(),
            Utc::now(),
        )
    }

    pub async fn refresh_proxies(self: &Arc<Self>) -> ProxyStats {
        if self
            .checking
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return self.stats().await;
        }

        self.live_working.store(0, Ordering::SeqCst);
        self.live_failed.store(0, Ordering::SeqCst);
        self.live_sample.lock().await.clear();

        let custom_list = {
            let mut guard = self.inner.write().await;
            guard.last_error = None;
            guard.working_proxies.clear();
            guard.failed_count = 0;
            guard.custom_proxies.clone()
        };
        let _ = self.app.emit("proxy-stats-updated", &self.stats().await);

        let result = self.run_refresh(custom_list).await;

        {
            let mut guard = self.inner.write().await;
            match result {
                Ok((total_found, working)) => {
                    guard.total_found = total_found;
                    guard.failed_count = total_found.saturating_sub(working.len());
                    if total_found == 0 {
                        guard.last_error = None;
                        guard.last_checked_at = None;
                    } else if working.is_empty() {
                        guard.last_error = Some(format!(
                            "Ни один из {total_found} указанных прокси не прошёл проверку Авито (недоступен или заблокирован QRATOR)."
                        ));
                        guard.last_checked_at = Some(Utc::now().to_rfc3339());
                    } else {
                        guard.last_error = None;
                        guard.last_checked_at = Some(Utc::now().to_rfc3339());
                    }
                    guard.working_proxies = working;
                    guard.proxy_cooldowns.clear();
                }
                Err(err) => {
                    guard.last_error = Some(err);
                    guard.last_checked_at = Some(Utc::now().to_rfc3339());
                }
            }
        }

        self.checking.store(false, Ordering::SeqCst);
        self.persist_and_emit().await;
        self.stats().await
    }

    async fn run_refresh(self: &Arc<Self>, custom_list: Vec<String>) -> Result<(usize, Vec<ProxyEntry>), String> {
        let candidates = expand_proxy_list(&custom_list, Some("http"));
        let total_found = candidates.len();
        if total_found == 0 {
            return Ok((0, Vec::new()));
        }

        {
            let mut guard = self.inner.write().await;
            guard.total_found = total_found;
        }
        let _ = self.app.emit("proxy-stats-updated", &self.stats().await);

        let ticker_mgr = self.clone();
        let ticker_handle = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(500));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            interval.tick().await;
            loop {
                interval.tick().await;
                let snap = ticker_mgr.stats().await;
                let _ = ticker_mgr.app.emit("proxy-stats-updated", &snap);
            }
        });

        // Only send `sessid` during proxy probing so burned/IP-bound QRATOR cookies
        // (`cfidsw-avito`, `pow_challenge`, `ft`, `u`, etc.) are never poisoned or rejected.
        let sessid_cookie = self
            .storage
            .load_session()
            .and_then(|s| s.cookies.into_iter().find(|c| c.name == "sessid" && !c.value.is_empty()));
        let sessid_cookie = Arc::new(sessid_cookie);

        let mut working: Vec<ProxyEntry> = stream::iter(candidates)
            .map(|url| {
                let sessid = sessid_cookie.clone();
                let mgr = self.clone();
                async move {
                    let outcome: Option<ProxyEntry> = async {
                        let jar = Arc::new(wreq::cookie::Jar::default());
                        if let Some(c) = sessid.as_ref() {
                            let domain = if c.domain.is_empty() { ".avito.ru" } else { &c.domain };
                            let path = if c.path.is_empty() { "/" } else { &c.path };
                            let sec = if c.secure { "; Secure" } else { "" };
                            jar.add(
                                format!("{}={}; Domain={}; Path={}{}", c.name, c.value, domain, path, sec),
                                "https://www.avito.ru",
                            );
                        }
                        let client = Client::builder()
                            .emulation(Emulation::Chrome136)
                            .cookie_provider(jar)
                            .connect_timeout(Duration::from_millis(4500))
                            .timeout(Duration::from_secs(10))
                            .build()
                            .ok()?;

                        let dial_url = to_dial_proxy_url(&url);
                        let proxy = Proxy::all(&dial_url).ok()?;
                        let t0 = Instant::now();
                        let api_resp = client
                            .get("https://www.avito.ru/web/1/profile/short")
                            .proxy(proxy.clone())
                            .timeout(Duration::from_secs(6))
                            .header("Accept", "application/json, text/plain, */*")
                            .header("Referer", "https://www.avito.ru/moskva")
                            .header("Sec-Fetch-Dest", "empty")
                            .header("Sec-Fetch-Mode", "cors")
                            .header("Sec-Fetch-Site", "same-origin")
                            .send()
                            .await
                            .ok()?;
                        let api_status = api_resp.status().as_u16();
                        if !matches!(api_status, 200 | 401) {
                            return None;
                        }
                        if api_status == 200 {
                            let api_body = api_resp.text().await.ok()?;
                            if api_body.contains("too-many-requests") || api_body.contains("Доступ ограничен") {
                                return None;
                            }
                        }

                        let head_resp = client
                            .head("https://www.avito.ru/moskva")
                            .proxy(proxy)
                            .timeout(Duration::from_secs(7))
                            .header(
                                "Accept",
                                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                            )
                            .header("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8")
                            .header("Sec-Fetch-Dest", "document")
                            .header("Sec-Fetch-Mode", "navigate")
                            .header("Sec-Fetch-Site", "none")
                            .header("Sec-Fetch-User", "?1")
                            .header("Upgrade-Insecure-Requests", "1")
                            .send()
                            .await
                            .ok()?;
                        if head_resp.status().as_u16() != 200 {
                            return None;
                        }
                        let latency_ms = t0.elapsed().as_millis() as u64;

                        Some(ProxyEntry {
                            url,
                            source: "Свой прокси".to_string(),
                            latency_ms,
                            is_custom: true,
                        })
                    }
                    .await;

                    match &outcome {
                        Some(entry) => {
                            mgr.live_working.fetch_add(1, Ordering::SeqCst);
                            let mut sample = mgr.live_sample.lock().await;
                            if sample.len() < 40 {
                                sample.push(entry.clone());
                            }
                        }
                        None => {
                            mgr.live_failed.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                    outcome
                }
            })
            .buffer_unordered(CUSTOM_CHECK_CONCURRENCY)
            .filter_map(|x| async move { x })
            .collect()
            .await;

        ticker_handle.abort();
        working.sort_by_key(|p| p.latency_ms);
        log::info!("[proxy] Verified {}/{} custom proxies", working.len(), total_found);

        Ok((total_found, working))
    }
}
fn to_dial_proxy_url(proxy_url: &str) -> String {
    if let Some(rest) = proxy_url.strip_prefix("socks5://") {
        format!("socks5h://{rest}")
    } else {
        proxy_url.to_string()
    }
}

pub fn normalize_proxy_line(raw: &str, default_proto: Option<&str>) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let cleaned = trimmed
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(',');
    if cleaned.is_empty() || cleaned.starts_with('#') {
        return None;
    }

    if cleaned.contains("://") {
        let parsed = url::Url::parse(cleaned).ok()?;
        let scheme = parsed.scheme().to_ascii_lowercase();
        if !matches!(
            scheme.as_str(),
            "http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h"
        ) {
            return None;
        }
        if parsed.host_str().is_none() || parsed.port().is_none() {
            return None;
        }
        return Some(cleaned.to_string());
    }

    let proto = default_proto.unwrap_or("http");

    // Format ip:port
    if let Some((host, port_str)) = cleaned.split_once(':') {
        if !port_str.contains(':') && !cleaned.contains('@') {
            if !host.is_empty()
                && host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            {
                if let Ok(port) = port_str.parse::<u16>() {
                    if port > 0 {
                        return Some(format!("{proto}://{host}:{port}"));
                    }
                }
            }
            return None;
        }
    }

    // Format ip:port:user:pass
    let mut parts = cleaned.splitn(5, ':');
    if let (Some(host), Some(port_s), Some(user), Some(pass), None) =
        (parts.next(), parts.next(), parts.next(), parts.next(), parts.next())
    {
        let host = host.trim();
        let user = user.trim();
        let pass = pass.trim();
        if let Ok(port) = port_s.trim().parse::<u16>() {
            if port > 0 && !host.is_empty() && !user.is_empty() {
                return Some(format!("{proto}://{user}:{pass}@{host}:{port}"));
            }
        }
    }

    // Format user:pass@ip:port
    if cleaned.contains('@') {
        let candidate = format!("{proto}://{cleaned}");
        let parsed = url::Url::parse(&candidate).ok()?;
        if parsed.host_str().is_some() && parsed.port().is_some() {
            return Some(candidate);
        }
    }

    None
}
pub(crate) fn is_proxy_cache_stale(
    working_empty: bool,
    last_checked_at: Option<&str>,
    now: chrono::DateTime<Utc>,
) -> bool {
    if working_empty {
        return true;
    }
    let Some(ts) = last_checked_at else {
        return true;
    };
    match chrono::DateTime::parse_from_rfc3339(ts) {
        Ok(dt) => now.signed_duration_since(dt.with_timezone(&Utc)) >= chrono::Duration::minutes(PROXY_CACHE_TTL_MINUTES),
        Err(_) => true,
    }
}

const MAX_RANGE_PORTS: u16 = 2000;

pub(crate) fn normalize_proxy_spec_line(raw: &str, default_proto: Option<&str>) -> Option<String> {
    if let Some(single) = normalize_proxy_line(raw, default_proto) {
        return Some(single);
    }
    let (head, start, end) = parse_port_range_spec(raw)?;
    if normalize_proxy_line(&format!("{head}:{start}"), default_proto).is_none() {
        return None;
    }
    let proto_prefix = if head.contains("://") {
        String::new()
    } else {
        format!("{}://", default_proto.unwrap_or("http"))
    };
    Some(format!("{proto_prefix}{head}:{start}-{end}"))
}

pub(crate) fn expand_proxy_list(lines: &[String], default_proto: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for raw in lines {
        if let Some((head, start, end)) = parse_port_range_spec(raw) {
            let capped_end = end.min(start.saturating_add(MAX_RANGE_PORTS - 1));
            for port in start..=capped_end {
                if let Some(norm) = normalize_proxy_line(&format!("{head}:{port}"), default_proto) {
                    if seen.insert(norm.clone()) {
                        out.push(norm);
                    }
                }
            }
        } else if let Some(norm) = normalize_proxy_line(raw, default_proto) {
            if seen.insert(norm.clone()) {
                out.push(norm);
            }
        }
    }
    out
}

fn parse_port_range_spec(raw: &str) -> Option<(String, u16, u16)> {
    let cleaned = raw
        .trim()
        .split_whitespace()
        .next()?
        .trim_end_matches(',')
        .replace('–', "-")
        .replace('—', "-");
    if cleaned.is_empty() || cleaned.starts_with('#') {
        return None;
    }
    let (head, tail) = cleaned.rsplit_once(':')?;
    if let Some(at_pos) = cleaned.rfind('@') {
        if head.len() <= at_pos {
            return None;
        }
    }
    let (s_str, e_str) = tail.split_once('-')?;
    let start = s_str.trim().parse::<u16>().ok()?;
    let end = e_str.trim().parse::<u16>().ok()?;
    if start == 0 || end < start {
        return None;
    }
    Some((head.to_string(), start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_single_and_port_range_specs() {
        assert_eq!(
            normalize_proxy_line(
                "http://user:pass@pool.example.com:10950",
                Some("http")
            )
            .as_deref(),
            Some("http://user:pass@pool.example.com:10950")
        );
        assert_eq!(
            normalize_proxy_spec_line(
                "http://user:pass@pool.example.com:10000–10002",
                Some("http")
            )
            .as_deref(),
            Some("http://user:pass@pool.example.com:10000-10002")
        );
        let expanded = expand_proxy_list(
            &["http://user:pass@pool.example.com:10000-10999".to_string()],
            Some("http"),
        );
        assert_eq!(expanded.len(), 1000);
        assert_eq!(
            expanded.first().map(String::as_str),
            Some("http://user:pass@pool.example.com:10000")
        );
        assert_eq!(
            expanded.last().map(String::as_str),
            Some("http://user:pass@pool.example.com:10999")
        );
        let capped = expand_proxy_list(
            &["http://user:pass@pool.example.com:10000-15000".to_string()],
            Some("http"),
        );
        assert_eq!(capped.len(), 2000);
    }
}
