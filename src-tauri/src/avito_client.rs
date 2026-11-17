use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::{STANDARD as BASE64_STANDARD, URL_SAFE_NO_PAD}, Engine as _};
use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use scraper::{Html, Selector};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::sync::RwLock;
use wreq::cookie::Jar;
use wreq::{Client, Method, Proxy, StatusCode};
use wreq_util::Emulation;
use crate::models::{
    AvitoAddressItem, AvitoAddressListResponse, ItemInfo, ProxyMode, SessionData, StoredCookie,
    UserInfo,
};
use crate::proxy::ProxyManager;
use crate::storage::Storage;

pub const SESSION_EXPIRED_MSG: &str =
    "Сессия устарела, пожалуйста, войдите в аккаунт авито заново";

pub struct AvitoClient {
    app: AppHandle,
    jar: Arc<Jar>,
    proxy_jar: Arc<Jar>,
    direct_client: Client,
    proxy_client: Client,
    proxy_manager: Arc<ProxyManager>,
    storage: Arc<Storage>,
    session_meta: RwLock<Option<SessionData>>,
}

pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub via_proxy: Option<String>,
    pub final_url: String,
}

impl AvitoClient {
    pub fn new(
        app: AppHandle,
        proxy_manager: Arc<ProxyManager>,
        storage: Arc<Storage>,
    ) -> Arc<Self> {
        let jar = Arc::new(Jar::default());
        let proxy_jar = Arc::new(Jar::default());
        let direct_client = Client::builder()
            .emulation(Emulation::Chrome136)
            .cookie_provider(jar.clone())
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .expect("Failed to build Avito direct client");
        let proxy_client = Client::builder()
            .emulation(Emulation::Chrome136)
            .cookie_provider(proxy_jar.clone())
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .expect("Failed to build Avito proxy client");

        let client = Arc::new(Self {
            app,
            jar,
            proxy_jar,
            direct_client,
            proxy_client,
            proxy_manager,
            storage,
            session_meta: RwLock::new(None),
        });
        if let Some(session) = client.storage.load_session() {
            client.apply_cookies_sync(&session.cookies);
            if let Ok(mut meta) = client.session_meta.try_write() {
                *meta = Some(session);
            }
        }

        client
    }

    fn is_auth_cookie(name: &str) -> bool {
        matches!(name, "sessid" | "rt")
    }

    fn add_cookie_to_jar(jar: &Jar, name: &str, value: &str, domain: &str, path: &str, secure: bool) {
        let domain = if domain.is_empty() { ".avito.ru" } else { domain };
        let path = if path.is_empty() { "/" } else { path };
        let secure_flag = if secure { "; Secure" } else { "" };
        jar.add(
            format!("{name}={value}; Domain={domain}; Path={path}{secure_flag}"),
            "https://www.avito.ru",
        );
    }

    fn apply_cookies_sync(&self, cookies: &[StoredCookie]) {
        self.jar.clear();
        self.proxy_jar.clear();
        for c in cookies {
            if !c.domain.contains("avito.ru") || c.name.trim().is_empty() {
                continue;
            }
            if !Self::is_auth_cookie(&c.name) {
                continue;
            }
            Self::add_cookie_to_jar(&self.jar, &c.name, &c.value, &c.domain, &c.path, c.secure);
            Self::add_cookie_to_jar(&self.proxy_jar, &c.name, &c.value, &c.domain, &c.path, c.secure);
        }
    }

    fn reset_jar_to_auth_only(jar: &Jar) -> bool {
        let mut has_non_auth = false;
        let mut auth_cookies: Vec<(String, String, String, String, bool)> = Vec::new();
        for c in jar.get_all() {
            if Self::is_auth_cookie(c.name()) {
                auth_cookies.push((
                    c.name().to_string(),
                    c.value().to_string(),
                    c.domain().unwrap_or(".avito.ru").to_string(),
                    c.path().unwrap_or("/").to_string(),
                    c.secure(),
                ));
            } else {
                has_non_auth = true;
            }
        }
        if !has_non_auth {
            return false;
        }
        jar.clear();
        for (name, value, domain, path, secure) in auth_cookies {
            Self::add_cookie_to_jar(jar, &name, &value, &domain, &path, secure);
        }
        true
    }

    pub async fn set_session(&self, cookies: Vec<StoredCookie>, user: Option<UserInfo>) -> Result<SessionData, String> {
        let filtered: Vec<StoredCookie> = cookies
            .into_iter()
            .filter(|c| c.domain.contains("avito.ru") && Self::is_auth_cookie(&c.name) && !c.value.is_empty())
            .collect();
        self.apply_cookies_sync(&filtered);
        let session = SessionData {
            cookies: filtered,
            user,
            saved_at: chrono::Utc::now().to_rfc3339(),
        };
        self.storage.save_session(&session)?;
        *self.session_meta.write().await = Some(session.clone());
        Ok(session)
    }

    pub async fn update_session_user(&self, user: UserInfo) {
        let mut guard = self.session_meta.write().await;
        if let Some(meta) = &mut *guard {
            meta.user = Some(user);
            let _ = self.storage.save_session(meta);
        }
    }

    pub async fn get_session(&self) -> Option<SessionData> {
        self.session_meta.read().await.clone()
    }

    pub async fn clear_session(&self) {
        self.jar.clear();
        self.proxy_jar.clear();
        *self.session_meta.write().await = None;
        self.storage.clear_session();
    }

    pub async fn has_sessid(&self) -> bool {
        self.jar
            .get_all()
            .any(|c| c.name() == "sessid" && !c.value().is_empty())
    }

    pub async fn has_rt(&self) -> bool {
        self.jar
            .get_all()
            .any(|c| c.name() == "rt" && !c.value().is_empty())
    }

    pub fn clear_cache(&self) {
        Self::reset_jar_to_auth_only(&self.jar);
        Self::reset_jar_to_auth_only(&self.proxy_jar);
    }

    pub async fn expire_and_notify(&self) {
        self.clear_session().await;
        let profile_dir = std::env::temp_dir().join("avito-autobuy-login-profile");
        let _ = std::fs::remove_dir_all(&profile_dir);
        let payload = crate::models::AuthStatusPayload {
            state: "idle".to_string(),
            message: SESSION_EXPIRED_MSG.to_string(),
            user: None,
            expired: true,
        };
        let _ = self.app.emit("auth-state-changed", &payload);
        let _ = self.app.emit(
            "session-expired",
            serde_json::json!({ "message": SESSION_EXPIRED_MSG }),
        );
    }

    fn sync_proxy_auth_to_main_jar(&self) {
        for c in self.proxy_jar.get_all() {
            if c.name() == "sessid" || c.name() == "rt" {
                let domain = c.domain().unwrap_or(".avito.ru");
                let path = c.path().unwrap_or("/");
                let secure_flag = if c.secure() { "; Secure" } else { "" };
                let cookie_str = format!(
                    "{}={}; Domain={}; Path={}{}",
                    c.name(),
                    c.value(),
                    domain,
                    path,
                    secure_flag
                );
                self.jar.add(cookie_str, "https://www.avito.ru");
            }
        }
    }

    pub async fn sync_jar_to_disk(&self) {
        let cookies: Vec<StoredCookie> = self
            .jar
            .get_all()
            .filter(|c| {
                Self::is_auth_cookie(c.name())
                    && !c.value().is_empty()
                    && c.domain().unwrap_or(".avito.ru").contains("avito.ru")
            })
            .map(|c| StoredCookie {
                name: c.name().to_string(),
                value: c.value().to_string(),
                domain: c.domain().unwrap_or(".avito.ru").to_string(),
                path: c.path().unwrap_or("/").to_string(),
                secure: c.secure(),
                http_only: c.http_only(),
            })
            .collect();

        if cookies.iter().any(|c| c.name == "sessid" && !c.value.is_empty()) {
            let mut guard = self.session_meta.write().await;
            let user = guard.as_ref().and_then(|s| s.user.clone());
            let updated = SessionData {
                cookies,
                user,
                saved_at: chrono::Utc::now().to_rfc3339(),
            };
            let _ = self.storage.save_session(&updated);
            *guard = Some(updated);
        }
    }

    fn attach_proxy(req: wreq::RequestBuilder, proxy_url: Option<&str>) -> Result<wreq::RequestBuilder, String> {
        if let Some(p_url) = proxy_url {
            let dial_url = if let Some(rest) = p_url.strip_prefix("socks5://") {
                format!("socks5h://{rest}")
            } else {
                p_url.to_string()
            };
            let proxy = Proxy::all(&dial_url).map_err(|e| format!("Invalid proxy {p_url}: {e}"))?;
            Ok(req.proxy(proxy))
        } else {
            Ok(req)
        }
    }

    async fn send_single(
        base_client: &Client,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
        proxy_url: Option<&str>,
    ) -> Result<(u16, String, bool, String), String> {
        let mut req = base_client
            .request(method, url)
            .timeout(Duration::from_secs(timeout_secs.max(1)));
        req = Self::attach_proxy(req, proxy_url)?;
        for (k, v) in headers {
            req = req.header(*k, *v);
        }
        if let Some(form_body) = raw_form_body {
            req = req
                .header("Content-Type", "application/x-www-form-urlencoded")
                .body(form_body.to_string());
        } else if let Some(body) = json_body {
            req = req.json(body);
        }
        let fut = async {
            let resp = req.send().await.map_err(|e| format!("Network error: {e}"))?;
            let status = resp.status().as_u16();
            let final_url = resp.uri().to_string();
            let has_set_cookie = resp
                .headers()
                .get_all(wreq::header::SET_COOKIE)
                .iter()
                .any(|v| {
                    let s = v.to_str().unwrap_or("");
                    s.starts_with("sessid=") || s.starts_with("rt=")
                });
            let text = match resp.text().await {
                Ok(text) => text,
                Err(err) => {
                    log::warn!("[http] body_read_failed HTTP {status}: {err}");
                    String::new()
                }
            };
            Ok((status, text, has_set_cookie, final_url))
        };
        tokio::time::timeout(Duration::from_secs(timeout_secs.max(1)), fut)
            .await
            .map_err(|_| format!("Request timeout ({timeout_secs}s)"))?
    }

    async fn solve_firewall_pow(
        base_client: &Client,
        jar: &Jar,
        referer_url: &str,
        proxy_url: Option<&str>,
    ) -> bool {
        let Some(challenge) = jar
            .get_all()
            .find(|c| c.name() == "pow_challenge" && !c.value().is_empty())
            .map(|c| c.value().to_string())
        else {
            return false;
        };

        let get_req = match Self::attach_proxy(
            base_client
                .post("https://www.avito.ru/web/3/firewallPow/get")
                .timeout(Duration::from_secs(10))
                .header("Accept", "*/*")
                .header("Origin", "https://www.avito.ru")
                .header("Referer", referer_url)
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors")
                .header("Sec-Fetch-Site", "same-origin")
                .json(&serde_json::json!({ "challenge": challenge })),
            proxy_url,
        ) {
            Ok(r) => r,
            Err(_) => return false,
        };
        let Ok(get_resp) = tokio::time::timeout(Duration::from_secs(10), get_req.send()).await else {
            return false;
        };
        let Ok(get_resp) = get_resp else {
            return false;
        };
        if !get_resp.status().is_success() {
            return false;
        }
        let Ok(get_json) = get_resp.json::<serde_json::Value>().await else {
            return false;
        };
        let Some(challenge_jwt) = get_json["success"]["result"]["challenge_jwt"].as_str() else {
            return false;
        };
        let Some((id, compl)) = parse_pow_jwt_payload(challenge_jwt) else {
            return false;
        };
        if compl > 6 {
            log::warn!("[pow] skipping excessive complexity {compl}");
            return false;
        }

        let challenge_jwt_owned = challenge_jwt.to_string();
        let Ok(Some(nonce)) = tokio::task::spawn_blocking(move || solve_pow_nonce(&id, compl)).await else {
            return false;
        };

        let ver_req = match Self::attach_proxy(
            base_client
                .post("https://www.avito.ru/web/3/firewallPow/verify")
                .timeout(Duration::from_secs(10))
                .header("Accept", "*/*")
                .header("Origin", "https://www.avito.ru")
                .header("Referer", referer_url)
                .header("Sec-Fetch-Dest", "empty")
                .header("Sec-Fetch-Mode", "cors")
                .header("Sec-Fetch-Site", "same-origin")
                .json(&serde_json::json!({ "challenge": challenge_jwt_owned, "nonce": nonce })),
            proxy_url,
        ) {
            Ok(r) => r,
            Err(_) => return false,
        };
        let Ok(ver_resp) = tokio::time::timeout(Duration::from_secs(10), ver_req.send()).await else {
            return false;
        };
        let Ok(ver_resp) = ver_resp else {
            return false;
        };
        if !ver_resp.status().is_success() {
            return false;
        }
        let Ok(ver_json) = ver_resp.json::<serde_json::Value>().await else {
            return false;
        };
        if ver_json["success"]["result"]["verified"].as_bool() == Some(true) {
            jar.add("pow_solved=1; Path=/; Max-Age=10; SameSite=Lax", "https://www.avito.ru");
            log::info!("[pow] QRATOR firewallPow verified (compl={compl}, nonce={nonce})");
            true
        } else {
            false
        }
    }

    async fn execute_once(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
        proxy_url: Option<&str>,
    ) -> Result<(u16, String, bool, String, bool), String> {
        let started = std::time::Instant::now();
        let via = proxy_url.unwrap_or("direct");
        let (base_client, target_jar) = if proxy_url.is_some() {
            (&self.proxy_client, &self.proxy_jar)
        } else {
            (&self.direct_client, &self.jar)
        };
        let res = match Self::send_single(
            base_client,
            method.clone(),
            url,
            headers,
            json_body,
            raw_form_body,
            timeout_secs,
            proxy_url,
        )
        .await
        {
            Ok(r) => r,
            Err(err) => {
                log::warn!(
                    "[http] {} {url} ({via}) FAILED in {}ms (timeout={timeout_secs}s): {err}",
                    method.as_str(),
                    started.elapsed().as_millis()
                );
                return Err(err);
            }
        };

        if res.0 == 439 && !url.contains("/web/3/firewallPow/") {
            log::info!(
                "[http] {} {url} ({via}) -> HTTP 439 ({}ms); solving firewallPow",
                method.as_str(),
                started.elapsed().as_millis()
            );
            if Self::solve_firewall_pow(base_client, target_jar, url, proxy_url).await {
                let retry = Self::send_single(
                    base_client,
                    method.clone(),
                    url,
                    headers,
                    json_body,
                    raw_form_body,
                    timeout_secs,
                    proxy_url,
                )
                .await?;
                log::info!(
                    "[http] {} {url} ({via}, after PoW) -> HTTP {} ({}ms, len={}, timeout={timeout_secs}s)",
                    method.as_str(),
                    retry.0,
                    started.elapsed().as_millis(),
                    retry.1.len()
                );
                return Ok((retry.0, retry.1, res.2 || retry.2, retry.3, true));
            }
        }
        if res.0 >= 400 {
            let summary = crate::logger::response_summary(&res.1);
            log::warn!(
                "[http] {} {url} ({via}) -> HTTP {} ({}ms, timeout={timeout_secs}s): {summary}",
                method.as_str(),
                res.0,
                started.elapsed().as_millis()
            );
        } else {
            log::info!(
                "[http] {} {url} ({via}) -> HTTP {} ({}ms, len={})",
                method.as_str(),
                res.0,
                started.elapsed().as_millis(),
                res.1.len()
            );
        }
        Ok((res.0, res.1, res.2, res.3, false))
    }
    fn is_rate_or_block(status: u16, body: &str) -> bool {
        if status == 429 || status == 439 {
            return true;
        }
        if status == 403 {
            return body.contains("too-many-requests")
                || body.contains("Доступ ограничен")
                || body.contains("firewall")
                || body.contains("captcha")
                || body.len() < 20_000 && !body.contains("item-view");
        }
        false
    }

    async fn try_direct(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
        last_err: &mut String,
        last_blocked: &mut Option<HttpResponse>,
    ) -> Option<HttpResponse> {
        let had_sessid = self.has_sessid().await;
        let mut res = self
            .execute_once(
                method.clone(),
                url,
                headers,
                json_body,
                raw_form_body,
                timeout_secs,
                None,
            )
            .await;
        if let Ok((status, ref body, cookie_updated, _, solved_pow)) = res {
            if cookie_updated {
                self.sync_jar_to_disk().await;
            }
            let sessid_revoked = had_sessid && !self.has_sessid().await;
            if sessid_revoked {
                log::warn!("[http] server cleared sessid on HTTP {status}; skipping rate-limit retry");
                return Some(HttpResponse {
                    status,
                    body: body.clone(),
                    via_proxy: None,
                    final_url: url.to_string(),
                });
            }
            if !solved_pow && Self::is_rate_or_block(status, body) && Self::reset_jar_to_auth_only(&self.jar) {
                log::info!("[http] direct hit HTTP {status}; cleared stale non-auth cookies and retrying");
                res = self
                    .execute_once(
                        method,
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                        None,
                    )
                    .await;
            }
        }
        match res {
            Ok((status, body, cookie_updated, final_url, _)) => {
                if cookie_updated {
                    self.sync_jar_to_disk().await;
                }
                if Self::is_rate_or_block(status, &body) {
                    self.proxy_manager
                        .mark_direct_rate_limited(Duration::from_secs(45))
                        .await;
                    *last_blocked = Some(HttpResponse {
                        status,
                        body,
                        via_proxy: None,
                        final_url,
                    });
                    None
                } else {
                    Some(HttpResponse {
                        status,
                        body,
                        via_proxy: None,
                        final_url,
                    })
                }
            }
            Err(err) => {
                *last_err = err;
                None
            }
        }
    }

    async fn try_proxies(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
        last_err: &mut String,
        last_blocked: &mut Option<HttpResponse>,
    ) -> Option<HttpResponse> {
        let candidates = self.proxy_manager.pick_proxies(5).await;
        for entry in candidates {
            match self
                .execute_once(
                    method.clone(),
                    url,
                    headers,
                    json_body,
                    raw_form_body,
                    timeout_secs,
                    Some(&entry.url),
                )
                .await
            {
                Ok((status, body, cookie_updated, final_url, _)) => {
                    if cookie_updated {
                        self.sync_proxy_auth_to_main_jar();
                        self.sync_jar_to_disk().await;
                    }
                    if status == 401 {
                        return Some(HttpResponse {
                            status,
                            body,
                            via_proxy: Some(entry.url),
                            final_url,
                        });
                    }
                    if Self::is_rate_or_block(status, &body) {
                        self.proxy_manager.mark_proxy_failed(&entry.url).await;
                        Self::reset_jar_to_auth_only(&self.proxy_jar);
                        *last_blocked = Some(HttpResponse {
                            status,
                            body,
                            via_proxy: Some(entry.url.clone()),
                            final_url,
                        });
                        continue;
                    }
                    return Some(HttpResponse {
                        status,
                        body,
                        via_proxy: Some(entry.url),
                        final_url,
                    });
                }
                Err(err) => {
                    self.proxy_manager.mark_proxy_failed(&entry.url).await;
                    Self::reset_jar_to_auth_only(&self.proxy_jar);
                    *last_err = err;
                }
            }
        }
        None
    }

    /// Sends an HTTP request to Avito honoring the configured proxy mode (`Hybrid`, `ProxyFirst`, `DirectOnly`).
    pub async fn send_avito_request(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        timeout_secs: u64,
    ) -> Result<HttpResponse, String> {
        self.send_avito_request_with_form(method, url, headers, json_body, None, timeout_secs)
            .await
    }

    pub async fn send_avito_form(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        form_body: &str,
        timeout_secs: u64,
    ) -> Result<HttpResponse, String> {
        self.send_avito_request_with_form(
            Method::POST,
            url,
            headers,
            None,
            Some(form_body),
            timeout_secs,
        )
        .await
    }

    async fn try_refresh_sessid(&self) -> bool {
        if !self.has_rt().await {
            return false;
        }
        log::info!("[auth] attempting sessid refresh via rt...");
        let Ok(resp) = self
            .send_avito_request_raw(
                Method::GET,
                "https://www.avito.ru/web/1/profile/short",
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9"),
                ],
                None,
                None,
                10,
            )
            .await
        else {
            return false;
        };
        if resp.status == 200 && self.has_sessid().await {
            self.sync_jar_to_disk().await;
            log::info!("[auth] sessid refreshed successfully via rt");
            return true;
        }
        log::warn!(
            "[auth] rt refresh failed (HTTP {}, has_sessid={})",
            resp.status,
            self.has_sessid().await
        );
        false
    }

    async fn send_avito_request_with_form(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
    ) -> Result<HttpResponse, String> {
        let had_session = self.has_sessid().await || self.has_rt().await;
        let mut resp = self
            .send_avito_request_raw(
                method.clone(),
                url,
                headers,
                json_body,
                raw_form_body,
                timeout_secs,
            )
            .await?;

        if had_session && (resp.status == 401 || !self.has_sessid().await) {
            if self.try_refresh_sessid().await {
                resp = self
                    .send_avito_request_raw(
                        method,
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                    )
                    .await?;
            }
            if resp.status == 401 || !self.has_sessid().await {
                log::warn!(
                    "[auth] session expired on {url} (HTTP {}); logging out",
                    resp.status
                );
                self.expire_and_notify().await;
            }
        }

        Ok(resp)
    }

    async fn send_avito_request_raw(
        &self,
        method: Method,
        url: &str,
        headers: &[(&str, &str)],
        json_body: Option<&serde_json::Value>,
        raw_form_body: Option<&str>,
        timeout_secs: u64,
    ) -> Result<HttpResponse, String> {
        let mode = self.proxy_manager.mode().await;
        let mut last_err = String::new();
        let mut last_blocked_resp: Option<HttpResponse> = None;
        match mode {
            ProxyMode::DirectOnly => {
                if let Some(resp) = self
                    .try_direct(
                        method.clone(),
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                        &mut last_err,
                        &mut last_blocked_resp,
                    )
                    .await
                {
                    return Ok(resp);
                }
            }
            ProxyMode::Hybrid => {
                if !self.proxy_manager.is_direct_cooled_down().await {
                    if let Some(resp) = self
                        .try_direct(
                            method.clone(),
                            url,
                            headers,
                            json_body,
                            raw_form_body,
                            timeout_secs,
                            &mut last_err,
                            &mut last_blocked_resp,
                        )
                        .await
                    {
                        return Ok(resp);
                    }
                }
                if let Some(resp) = self
                    .try_proxies(
                        method.clone(),
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                        &mut last_err,
                        &mut last_blocked_resp,
                    )
                    .await
                {
                    return Ok(resp);
                }
                if self.proxy_manager.is_direct_cooled_down().await {
                    if let Some(resp) = self
                        .try_direct(
                            method,
                            url,
                            headers,
                            json_body,
                            raw_form_body,
                            timeout_secs,
                            &mut last_err,
                            &mut last_blocked_resp,
                        )
                        .await
                    {
                        return Ok(resp);
                    }
                }
            }
            ProxyMode::ProxyFirst => {
                if let Some(resp) = self
                    .try_proxies(
                        method.clone(),
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                        &mut last_err,
                        &mut last_blocked_resp,
                    )
                    .await
                {
                    return Ok(resp);
                }
                if let Some(resp) = self
                    .try_direct(
                        method,
                        url,
                        headers,
                        json_body,
                        raw_form_body,
                        timeout_secs,
                        &mut last_err,
                        &mut last_blocked_resp,
                    )
                    .await
                {
                    return Ok(resp);
                }
            }
        }

        if let Some(blocked) = last_blocked_resp {
            Ok(blocked)
        } else {
            Err(if last_err.is_empty() {
                "Не удалось выполнить запрос к Авито".to_string()
            } else {
                last_err
            })
        }
    }

    pub async fn prewarm_session(&self) -> Result<(), String> {
        let resp = self
            .send_avito_request(
                Method::GET,
                "https://www.avito.ru/web/1/profile/short",
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9"),
                ],
                None,
                4,
            )
            .await?;
        if resp.status == 401 || !self.has_sessid().await {
            return Err("Сессия Авито истекла — войдите в аккаунт заново".to_string());
        }
        if Self::is_rate_or_block(resp.status, &resp.body) {
            return Err(format!(
                "Авито ограничил доступ при прогреве (HTTP {})",
                resp.status
            ));
        }
        Ok(())
    }

    pub async fn verify_session(&self) -> Result<bool, String> {
        if !self.has_sessid().await {
            if self.has_rt().await && self.try_refresh_sessid().await {
                return Ok(true);
            }
            return Ok(false);
        }
        let resp = self
            .send_avito_request(
                Method::GET,
                "https://www.avito.ru/web/1/profile/short",
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9"),
                ],
                None,
                8,
            )
            .await?;
        if resp.status == 401 || !self.has_sessid().await {
            return Ok(false);
        }
        if Self::is_rate_or_block(resp.status, &resp.body) {
            return Err(format!(
                "Авито временно ограничил проверку сессии (HTTP {})",
                resp.status
            ));
        }
        Ok(resp.status == StatusCode::OK.as_u16() && self.has_sessid().await)
    }

    pub async fn fetch_account_profile(&self) -> Result<Option<UserInfo>, String> {
        if !self.has_sessid().await {
            return Ok(None);
        }

        // First call profile/short so Avito can refresh `sessid` via `rt` if needed
        let short_resp = self
            .send_avito_request(
                Method::GET,
                "https://www.avito.ru/web/1/profile/short",
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9"),
                ],
                None,
                12,
            )
            .await;

        if !self.has_sessid().await {
            log::warn!("[auth] sessid was cleared by Avito during profile/short check; session expired");
            return Ok(None);
        }

        let mut user = UserInfo::default();
        match short_resp {
            Ok(resp) => {
                if resp.status == 401 {
                    return Ok(None);
                }
                if resp.status == StatusCode::OK.as_u16() {
                    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&resp.body) {
                        if let Some(id) = json.get("id").and_then(|v| v.as_i64()) {
                            user.id = Some(id);
                        } else if let Some(id) = json.get("userId").and_then(|v| v.as_i64()) {
                            user.id = Some(id);
                        }
                        if let Some(name) = json.get("name").and_then(|v| v.as_str()) {
                            user.name = name.to_string();
                        }
                        if let Some(phone) = json.get("phone").and_then(|v| v.as_str()) {
                            user.phone = phone.to_string();
                        }
                        if let Some(avatar) = json
                            .get("avatar")
                            .and_then(|a| a.get("256x256").or_else(|| a.get("128x128")))
                            .and_then(|v| v.as_str())
                        {
                            user.avatar = avatar.to_string();
                        }
                    }
                }
            }
            Err(err) => {
                return Err(err);
            }
        }
        // Fetch full profile HTML if name or avatar is still missing (exact match with engine.js)
        if user.name.is_empty() || user.avatar.is_empty() {
            if let Ok(prof_resp) = self
                .send_avito_request(
                    Method::GET,
                    "https://www.avito.ru/profile",
                    &[
                        ("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8"),
                        ("Accept-Language", "ru-RU,ru;q=0.9"),
                    ],
                    None,
                    12,
                )
                .await
            {
                if prof_resp.status == 200 {
                    let block_re = Regex::new(r#"data-marker="profile-sidebar-head/avatar"[\s\S]{0,600}"#).ok();
                    if let Some(block) = block_re.and_then(|re| re.find(&prof_resp.body)) {
                        let snippet = block.as_str();
                        if user.name.is_empty() {
                            if let Some(title_re) = Regex::new(r#"title="([^"]+)""#).ok() {
                                if let Some(cap) = title_re.captures(snippet) {
                                    user.name = cap[1].trim().to_string();
                                }
                            }
                        }
                        if user.avatar.is_empty() {
                            if let Some(img_re) = Regex::new(r#"background-image:\s*url\(&quot;([^&]+)&quot;\)|background-image:\s*url\(([^)]+)\)"#).ok() {
                                if let Some(cap) = img_re.captures(snippet) {
                                    let url = cap.get(1).or_else(|| cap.get(2)).map(|m| m.as_str()).unwrap_or("");
                                    user.avatar = url.trim_matches(|c| c == '"' || c == '\'').to_string();
                                }
                            }
                        }
                    }
                    if user.name.is_empty() {
                        if let Some(m) = Regex::new(r#""name"\s*:\s*"([^"]+)""#).ok().and_then(|r| r.captures(&prof_resp.body)) {
                            let candidate = m[1].trim();
                            if !candidate.is_empty() && candidate.len() < 80 {
                                user.name = candidate.to_string();
                            }
                        }
                    }
                }
            }
        }


        if !self.has_sessid().await {
            return Ok(None);
        }
        if user.name.is_empty() {
            if let Some(saved) = self.get_session().await.and_then(|s| s.user) {
                if !saved.name.is_empty() {
                    user.name = saved.name;
                    if user.avatar.is_empty() {
                        user.avatar = saved.avatar;
                    }
                    if user.id.is_none() {
                        user.id = saved.id;
                    }
                }
            }
        }

        if user.name.is_empty() {
            user.name = "Пользователь Авито".to_string();
        }
        if user.avatar.is_empty() {
            user.avatar = "https://avito.st/stub_avatars/%D0%98/2_256x256.png".to_string();
        }

        self.update_session_user(user.clone()).await;
        Ok(Some(user))
    }

    pub async fn check_item(&self, raw_url: &str) -> Result<ItemInfo, String> {
        let url = raw_url.trim();
        if !url.contains("avito.ru") {
            return Err("Введите корректную ссылку на объявление Авито".to_string());
        }
        if extract_item_id(url).is_none() {
            return Err("Не удалось определить ID товара в ссылке".to_string());
        }

        let resp = self
            .send_avito_request(
                Method::GET,
                url,
                &[
                    (
                        "Accept",
                        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                    ),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Sec-Fetch-Dest", "document"),
                    ("Sec-Fetch-Mode", "navigate"),
                    ("Sec-Fetch-Site", "none"),
                    ("Sec-Fetch-User", "?1"),
                    ("Upgrade-Insecure-Requests", "1"),
                ],
                None,
                18,
            )
            .await?;

        if Self::is_rate_or_block(resp.status, &resp.body) {
            let msg = match self.proxy_manager.mode().await {
                ProxyMode::DirectOnly => format!(
                    "Авито временно ограничил запросы (HTTP {}). Подождите 1–2 минуты, смените IP (VPN) или включите режим «Гибридный» с прокси.",
                    resp.status
                ),
                ProxyMode::Hybrid | ProxyMode::ProxyFirst => format!(
                    "Авито временно ограничил запросы (HTTP {}). Откройте окно «Прокси» и обновите список рабочих прокси.",
                    resp.status
                ),
            };
            return Err(msg);
        }

        if resp.status == 404 || resp.status == 410 {
            return Err("Объявление не найдено (404)".to_string());
        }

        let mut parsed = parse_avito_item_html(url, &resp.body, resp.via_proxy);
        if parsed.not_found {
            return Err("Объявление не найдено или было удалено".to_string());
        }
        if let Some(img_url) = parsed.image.take() {
            parsed.image = Some(self.resolve_accessible_image_url(&img_url).await);
        }
        Ok(parsed)
    }
    pub async fn list_addresses(&self) -> Result<AvitoAddressListResponse, String> {
        if !self.has_sessid().await {
            return Err("Требуется авторизация в аккаунте Авито".to_string());
        }
        let resp = self
            .send_avito_request(
                Method::GET,
                "https://www.avito.ru/web/1/addresses",
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Referer", "https://www.avito.ru/profile/address"),
                    ("X-Platform", "web"),
                    ("Sec-Fetch-Dest", "empty"),
                    ("Sec-Fetch-Mode", "cors"),
                    ("Sec-Fetch-Site", "same-origin"),
                ],
                None,
                12,
            )
            .await?;
        if resp.status == 401 {
            return Err("Сессия Авито истекла (401). Войдите заново.".to_string());
        }
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("Ошибка загрузки адресов (HTTP {})", resp.status));
        }
        let val: serde_json::Value =
            serde_json::from_str(&resp.body).map_err(|e| format!("Ошибка парсинга адресов: {e}"))?;
        let res = val.get("result").unwrap_or(&val);
        let geo_session_id = res
            .get("geoSessionId")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let is_add_available = res
            .get("isAddAvailable")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let list = res
            .get("list")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        let id = item.get("id").and_then(|v| v.as_i64())?;
                        let is_default = item
                            .get("isDefault")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let desc = item.get("description");
                        let location = desc
                            .and_then(|d| d.get("location"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let house = desc
                            .and_then(|d| d.get("house"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let full_text = if house.is_empty() {
                            location.clone()
                        } else if location.is_empty() {
                            house.clone()
                        } else {
                            format!("{location}, {house}")
                        };
                        Some(AvitoAddressItem {
                            id,
                            is_default,
                            location,
                            house,
                            full_text,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(AvitoAddressListResponse {
            geo_session_id,
            is_add_available,
            list,
        })
    }

    pub async fn set_default_address(&self, address_id: i64, geo_session_id: &str) -> Result<(), String> {
        let mut gsid = geo_session_id.trim().to_string();
        if gsid.is_empty() {
            gsid = self.list_addresses().await?.geo_session_id;
        }
        let mut u = url::Url::parse("https://www.avito.ru/web/1/addresses/set-default")
            .map_err(|e| e.to_string())?;
        u.query_pairs_mut()
            .append_pair("geoSessionId", &gsid)
            .append_pair("geox", &gsid);
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("addressId", &address_id.to_string());
            form.append_pair("geoSessionId", &gsid);
            form.finish()
        };
        let resp = self
            .send_avito_form(
                u.as_str(),
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Origin", "https://www.avito.ru"),
                    ("Referer", "https://www.avito.ru/profile/address"),
                    ("X-Platform", "web"),
                ],
                &body,
                12,
            )
            .await?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("Ошибка выбора адреса по умолчанию (HTTP {})", resp.status));
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
            if v.get("status").and_then(|s| s.as_str()) != Some("ok") {
                let msg = v
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("Авито отклонил изменение адреса по умолчанию");
                return Err(msg.to_string());
            }
        }
        Ok(())
    }

    pub async fn delete_address(&self, address_id: i64, geo_session_id: &str) -> Result<(), String> {
        let mut gsid = geo_session_id.trim().to_string();
        if gsid.is_empty() {
            gsid = self.list_addresses().await?.geo_session_id;
        }
        let mut u = url::Url::parse("https://www.avito.ru/web/1/addresses/delete")
            .map_err(|e| e.to_string())?;
        u.query_pairs_mut()
            .append_pair("geoSessionId", &gsid)
            .append_pair("geox", &gsid);
        let body = {
            let mut form = url::form_urlencoded::Serializer::new(String::new());
            form.append_pair("addressId", &address_id.to_string());
            form.append_pair("geoSessionId", &gsid);
            form.finish()
        };
        let resp = self
            .send_avito_form(
                u.as_str(),
                &[
                    ("Accept", "application/json, text/plain, */*"),
                    ("Accept-Language", "ru-RU,ru;q=0.9,en-US;q=0.8"),
                    ("Origin", "https://www.avito.ru"),
                    ("Referer", "https://www.avito.ru/profile/address"),
                    ("X-Platform", "web"),
                ],
                &body,
                12,
            )
            .await?;
        if resp.status < 200 || resp.status >= 300 {
            return Err(format!("Ошибка удаления адреса (HTTP {})", resp.status));
        }
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.body) {
            if v.get("status").and_then(|s| s.as_str()) != Some("ok") {
                let msg = v
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(|m| m.as_str())
                    .unwrap_or("Авито не подтвердил удаление адреса");
                return Err(msg.to_string());
            }
        }
        Ok(())
    }

    async fn resolve_accessible_image_url(&self, raw_url: &str) -> String {
        let candidates = build_image_shard_candidates(raw_url);
        let mut tasks = FuturesUnordered::new();

        for (idx, cand) in candidates.iter().take(4).cloned().enumerate() {
            let client = self.direct_client.clone();
            tasks.push(async move {
                if idx > 0 {
                    tokio::time::sleep(Duration::from_millis(220)).await;
                }
                let req = client
                    .head(&cand)
                    .timeout(Duration::from_millis(1600))
                    .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8");
                let ok = match tokio::time::timeout(Duration::from_millis(1700), req.send()).await {
                    Ok(Ok(resp)) => resp.status().is_success(),
                    _ => false,
                };
                (idx, cand, ok)
            });
        }

        while let Some((idx, cand, ok)) = tasks.next().await {
            if ok {
                if idx > 0 {
                    log::info!("[img] image CDN failover: {raw_url} -> {cand}");
                }
                return cand;
            }
        }

        let proxies = self.proxy_manager.pick_proxies(2).await;
        for entry in proxies {
            if let Ok(req) = Self::attach_proxy(
                self.proxy_client
                    .get(raw_url)
                    .timeout(Duration::from_secs(4))
                    .header("Accept", "image/avif,image/webp,image/apng,image/*,*/*;q=0.8"),
                Some(&entry.url),
            ) {
                if let Ok(Ok(resp)) = tokio::time::timeout(Duration::from_secs(4), req.send()).await {
                    if resp.status().is_success() {
                        let mime = resp
                            .headers()
                            .get(wreq::header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("image/jpeg")
                            .split(';')
                            .next()
                            .unwrap_or("image/jpeg")
                            .trim()
                            .to_string();
                        if let Ok(bytes) = resp.bytes().await {
                            if !bytes.is_empty() && bytes.len() <= 350 * 1024 {
                                log::info!("[img] fetched thumbnail via proxy ({} bytes)", bytes.len());
                                return format!(
                                    "data:{mime};base64,{}",
                                    BASE64_STANDARD.encode(&bytes)
                                );
                            }
                        }
                    }
                }
            }
        }

        log::warn!("[img] all CDN probes failed for {raw_url}");
        raw_url.to_string()
    }
}

pub fn extract_item_id(url: &str) -> Option<i64> {
    let re = Regex::new(r"_(\d+)(?:[?#]|$)").ok()?;
    if let Some(cap) = re.captures(url.trim()) {
        return cap[1].parse::<i64>().ok();
    }
    let fallback = Regex::new(r"/(\d{7,15})(?:[?#]|$)").ok()?;
    fallback
        .captures(url.trim())
        .and_then(|c| c[1].parse::<i64>().ok())
}

pub(crate) fn parse_avito_item_html(url: &str, html: &str, via_proxy: Option<String>) -> ItemInfo {
    let mut title = String::new();
    let mut price_text = String::new();
    let mut price_num: Option<i64> = None;
    let mut image: Option<String> = None;
    let mut params: Vec<String> = Vec::new();
    let mut ssr_delivery = false;
    let mut ssr_reserved = false;
    let mut ssr_deleted = false;
    let mut queue_id: Option<String> = None;
    // 1. Extract SSR __staticRouterHydrationData
    if let Ok(re) = Regex::new(r#"window\.__staticRouterHydrationData\s*=\s*JSON\.parse\(("[\s\S]*?")\)\s*;?"#) {
        if let Some(caps) = re.captures(html) {
            if let Ok(inner_json_str) = serde_json::from_str::<String>(&caps[1]) {
                if let Ok(hydration) = serde_json::from_str::<serde_json::Value>(&inner_json_str) {
                    if let Some(loader_map) = hydration.get("loaderData").and_then(|v| v.as_object()) {
                        for val in loader_map.values() {
                            if let Some(bi) = val.get("buyerItem") {
                                if let Some(item) = bi.get("item") {
                                    if let Some(t) = item.get("title").and_then(|v| v.as_str()) {
                                        title = t.trim().to_string();
                                    }
                                    if let Some(p) = item.get("price").or_else(|| item.get("priceDetailed")) {
                                        if let Some(v) = p.get("value").and_then(|x| x.as_i64()) {
                                            price_num = Some(v);
                                        } else if let Some(s) = p.get("value").and_then(|x| x.as_str()) {
                                            let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
                                            if let Ok(n) = digits.parse::<i64>() {
                                                price_num = Some(n);
                                            }
                                        }
                                        if let Some(full) = p.get("fullString").and_then(|x| x.as_str()) {
                                            price_text = full.trim().to_string();
                                        } else if let Some(s) = p.get("metric").and_then(|x| x.as_str()) {
                                            if !s.is_empty() && price_num.is_some() {
                                                price_text = format!("{} {}", price_num.unwrap(), s);
                                            }
                                        }
                                    }
                                    let deliv = item.get("deliveryInfo").or_else(|| bi.get("deliveryInfo"));
                                    ssr_delivery = deliv
                                        .and_then(|d| d.get("isDelivery"))
                                        .or_else(|| item.get("isDelivery"))
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    ssr_reserved = deliv
                                        .and_then(|d| d.get("isReserved"))
                                        .or_else(|| item.get("isReserved"))
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    ssr_deleted = item
                                        .get("isDeleted")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    image = extract_ssr_primary_image(bi, item);
                                    if let Some(sd) = bi.get("safeDealDesktop").or_else(|| val.get("safeDealDesktop")) {
                                        if let Some(mq) = sd.get("modalUserQueueConfig").or_else(|| bi.get("modalUserQueueConfig")) {
                                            if mq.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
                                                if let Some(u) = mq.get("uuid").and_then(|v| v.as_str()) {
                                                    if !u.trim().is_empty() {
                                                        queue_id = Some(u.trim().to_string());
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    if queue_id.is_none() {
        if let Ok(re) = Regex::new(r#""modalUserQueueConfig"\s*:\s*\{[^}]*?"uuid"\s*:\s*"([a-f0-9-]{36})""#) {
            if let Some(caps) = re.captures(html) {
                queue_id = Some(caps[1].to_string());
            }
        }
    }

    // 2. HTML DOM parsing with `scraper` (parity with engine.js selectors)
    let doc = Html::parse_document(html);
    let body_text_normalized = doc
        .root_element()
        .text()
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    let not_found_text = body_text_normalized.contains("Объявление не найдено")
        || body_text_normalized.contains("Такой страницы на Авито нет")
        || body_text_normalized.contains("К сожалению, эта страница не найдена");

    if title.is_empty() {
        if let Ok(sel) = Selector::parse("[data-marker='item-view/title-info'], h1") {
            if let Some(el) = doc.select(&sel).next() {
                let t = el.text().collect::<Vec<_>>().join(" ").trim().to_string();
                if !t.is_empty() {
                    title = t;
                }
            }
        }
    }

    if price_num.is_none() || price_text.is_empty() {
        if let Ok(sel) = Selector::parse("[itemprop='price'], [data-marker='item-view/item-price']") {
            for el in doc.select(&sel) {
                if price_num.is_none() {
                    if let Some(content) = el.value().attr("content") {
                        let digits: String = content.chars().filter(|c| c.is_ascii_digit()).collect();
                        if let Ok(n) = digits.parse::<i64>() {
                            price_num = Some(n);
                        }
                    }
                }
                let raw_t = el.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
                if price_text.is_empty() && !raw_t.is_empty() {
                    price_text = raw_t.clone();
                }
                if price_num.is_none() {
                    let digits: String = raw_t.chars().filter(|c| c.is_ascii_digit()).collect();
                    if let Ok(n) = digits.parse::<i64>() {
                        price_num = Some(n);
                    }
                }
            }
        }
    }

    if price_text.is_empty() {
        if let Some(n) = price_num {
            price_text = format!("{n} ₽");
        } else {
            price_text = "Цена не указана".to_string();
        }
    }

    if image.is_none() {
        let dom_selectors = [
            "[data-marker='image-frame/image-wrapper'] img",
            "img[fetchpriority='high'][src*='img.avito.st/image/']",
            "img[src*='img.avito.st/image/']",
            "meta[property='og:image']",
        ];
        'outer: for sel_str in dom_selectors {
            let Ok(sel) = Selector::parse(sel_str) else {
                continue;
            };
            for el in doc.select(&sel) {
                let alt = el.value().attr("alt").unwrap_or("");
                let marker = el.value().attr("data-marker").unwrap_or("");
                if alt == "Аватар" || marker.starts_with("badge-image") {
                    continue;
                }
                if let Some(src) = el.value().attr("src").or_else(|| el.value().attr("content")) {
                    let trimmed = src.trim();
                    if !trimmed.is_empty()
                        && !trimmed.starts_with("data:")
                        && !trimmed.contains("/icons/touch-icon")
                    {
                        image = Some(trimmed.to_string());
                        break 'outer;
                    }
                }
            }
        }
    }
    if let Ok(sel) = Selector::parse("[data-marker*='item-view/item-params'] li") {
        for li in doc.select(&sel).take(12) {
            let t = li.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
            if !t.is_empty() {
                params.push(t);
            }
        }
    }

    let has_delivery_btn = Selector::parse("button[data-marker='delivery-item-button-main']")
        .ok()
        .map(|sel| doc.select(&sel).next().is_some())
        .unwrap_or(false)
        || html.contains("delivery-item-button-main");

    let no_stock = ssr_reserved
        || body_text_normalized.contains("Временно нет в наличии")
        || body_text_normalized.contains("Товар закончился")
        || body_text_normalized.contains("Товар зарезервирован")
        || body_text_normalized.contains("Объявление снято с публикации");

    let not_found = ssr_deleted || (not_found_text && title.is_empty());

    // Pre-drop / out-of-stock items MUST remain schedulable with `noStock: true` warning.
    let is_delivery_supported = has_delivery_btn || ssr_delivery || no_stock;
    if title.is_empty() {
        title = "Товар Авито".to_string();
    }

    ItemInfo {
        url: url.to_string(),
        title,
        price_text,
        price_num,
        image,
        params,
        is_delivery_supported,
        no_stock,
        not_found,
        via_proxy,
        queue_id,
    }
}

fn pick_best_image_url(obj: &serde_json::Value) -> Option<String> {
    for size_key in ["1280x960", "640x480", "original", "url", "150x110", "75x55"] {
        if let Some(u) = obj.get(size_key).and_then(|v| v.as_str()).map(str::trim) {
            if !u.is_empty() {
                return Some(u.to_string());
            }
        }
    }
    if let Some(map) = obj.as_object() {
        for v in map.values() {
            if let Some(u) = v.as_str().map(str::trim) {
                if u.starts_with("http://") || u.starts_with("https://") {
                    return Some(u.to_string());
                }
            }
        }
    }
    None
}

fn extract_ssr_primary_image(bi: &serde_json::Value, item: &serde_json::Value) -> Option<String> {
    let media = bi
        .get("galleryInfo")
        .and_then(|g| g.get("media"))
        .and_then(|a| a.as_array());

    if let Some(listing_id) = item.get("listingImage").and_then(|v| v.as_i64()) {
        if let Some(arr) = media {
            if let Some(hit) = arr.iter().find(|m| {
                m.get("entityId").and_then(|v| v.as_i64()) == Some(listing_id)
                    && m.get("isVideo").and_then(|v| v.as_bool()) != Some(true)
            }) {
                if let Some(u) = hit.get("urls").and_then(pick_best_image_url) {
                    return Some(u);
                }
            }
        }
    }

    if let Some(arr) = media {
        if let Some(first_photo) = arr
            .iter()
            .find(|m| m.get("isVideo").and_then(|v| v.as_bool()) != Some(true))
        {
            if let Some(u) = first_photo.get("urls").and_then(pick_best_image_url) {
                return Some(u);
            }
        }
    }

    if let Some(first_url_map) = item
        .get("imageUrls")
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
    {
        if let Some(u) = pick_best_image_url(first_url_map) {
            return Some(u);
        }
    }

    if let Some(u) = item
        .get("listingImageUrl")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(u.to_string());
    }

    bi.get("gallery")
        .and_then(|g| g.get("images"))
        .and_then(|a| a.as_array())
        .and_then(|a| a.first())
        .and_then(pick_best_image_url)
}

pub(crate) fn build_image_shard_candidates(raw_url: &str) -> Vec<String> {
    let mut out = vec![raw_url.to_string()];
    let Ok(parsed) = url::Url::parse(raw_url) else {
        return out;
    };
    let Some(host) = parsed.host_str() else {
        return out;
    };
    if host.ends_with(".img.avito.st") {
        for shard in [
            "10.img.avito.st",
            "00.img.avito.st",
            "30.img.avito.st",
            "70.img.avito.st",
            "80.img.avito.st",
        ] {
            if !host.eq_ignore_ascii_case(shard) {
                let mut alt = parsed.clone();
                if alt.set_host(Some(shard)).is_ok() {
                    out.push(alt.to_string());
                }
            }
        }
    }
    out
}
fn parse_pow_jwt_payload(jwt: &str) -> Option<(String, usize)> {
    let mut parts = jwt.split('.');
    let _header = parts.next()?;
    let payload_b64 = parts.next()?.trim_end_matches('=');
    let bytes = URL_SAFE_NO_PAD.decode(payload_b64).ok()?;
    let val: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let id = val["id"].as_str()?.to_string();
    let compl = val["compl"].as_u64()? as usize;
    Some((id, compl))
}

fn digest_has_leading_zero_hex(digest: &[u8], compl: usize) -> bool {
    let full_bytes = compl / 2;
    if full_bytes > digest.len() {
        return false;
    }
    if digest[..full_bytes].iter().any(|&b| b != 0) {
        return false;
    }
    if compl % 2 == 1 {
        return digest.get(full_bytes).is_some_and(|&b| b < 16);
    }
    true
}

fn solve_pow_nonce(id: &str, compl: usize) -> Option<u64> {
    use std::fmt::Write;
    if compl > 6 {
        return None;
    }
    let mut buf = String::with_capacity(id.len() + 22);
    for nonce in 0u64..100_000_000 {
        buf.clear();
        let _ = write!(buf, "{id}:{nonce}");
        let digest = Sha256::digest(buf.as_bytes());
        if digest_has_leading_zero_hex(&digest, compl) {
            return Some(nonce);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_pow_and_validates_leading_zero_hex() {
        let jwt_payload = URL_SAFE_NO_PAD.encode(r#"{"id":"abc-123","compl":3}"#);
        let fake_jwt = format!("hdr.{jwt_payload}.sig");
        let (id, compl) = parse_pow_jwt_payload(&fake_jwt).expect("jwt parses");
        assert_eq!(id, "abc-123");
        assert_eq!(compl, 3);

        let nonce = solve_pow_nonce(&id, compl).expect("nonce found");
        let digest = Sha256::digest(format!("{id}:{nonce}").as_bytes());
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert!(hex.starts_with("000"), "expected 000 prefix, got {hex}");
    }

    #[test]
    fn drops_non_auth_cookies_from_jars() {
        let jar = Jar::default();
        AvitoClient::add_cookie_to_jar(&jar, "sessid", "s123", ".avito.ru", "/", true);
        AvitoClient::add_cookie_to_jar(&jar, "rt", "r123", ".avito.ru", "/", true);
        AvitoClient::add_cookie_to_jar(&jar, "cfidsw-avito", "bad", ".avito.ru", "/", true);
        AvitoClient::add_cookie_to_jar(&jar, "_adcc", "bad2", ".avito.ru", "/", true);
        assert!(AvitoClient::reset_jar_to_auth_only(&jar));
        let names: Vec<String> = jar.get_all().map(|c| c.name().to_string()).collect();
        assert!(names.contains(&"sessid".to_string()));
        assert!(names.contains(&"rt".to_string()));
        assert!(!names.contains(&"cfidsw-avito".to_string()));
        assert!(!names.contains(&"_adcc".to_string()));
        assert!(!AvitoClient::reset_jar_to_auth_only(&jar));
    }

    #[test]
    fn extracts_first_item_image_from_gallery_info_over_touch_icon() {
        let hydration = serde_json::json!({
            "loaderData": {
                "catalog-or-main-or-item": {
                    "buyerItem": {
                        "galleryInfo": {
                            "media": [
                                { "entityId": 100, "isVideo": true, "urls": { "640x480": "https://img.avito.st/video_thumb.jpg" } },
                                { "entityId": 101, "isVideo": false, "urls": { "1280x960": "https://50.img.avito.st/first_photo.jpg", "640x480": "https://50.img.avito.st/first_640.jpg" } },
                                { "entityId": 102, "isVideo": false, "urls": { "1280x960": "https://90.img.avito.st/second_photo.jpg" } }
                            ]
                        },
                        "item": {
                            "title": "Nike air max 97",
                            "listingImage": 101,
                            "imageUrls": [
                                { "1280x960": "https://50.img.avito.st/first_photo.jpg" }
                            ],
                            "deliveryInfo": { "isDelivery": true }
                        }
                    }
                }
            }
        });
        let escaped = serde_json::to_string(&hydration.to_string()).unwrap();
        let html = format!(
            r#"<html><head><meta property="og:image" content="https://m.avito.ru/icons/touch-icon-512x512.png" /></head>
            <body><img alt="Аватар" src="https://10.img.avito.st/image/1/avatar.jpg" />
            <script>window.__staticRouterHydrationData = JSON.parse({escaped});</script></body></html>"#
        );
        let info = parse_avito_item_html("https://www.avito.ru/test_3711314362", &html, None);
        assert_eq!(info.image.as_deref(), Some("https://50.img.avito.st/first_photo.jpg"));
    }

    #[test]
    fn builds_edgecdn_fallback_shards_for_avito_images() {
        let src = "https://50.img.avito.st/image/1/1.test.sig";
        let list = build_image_shard_candidates(src);
        assert_eq!(list[0], src);
        assert_eq!(list[1], "https://10.img.avito.st/image/1/1.test.sig");
        assert_eq!(list[2], "https://00.img.avito.st/image/1/1.test.sig");
        assert!(list.contains(&"https://70.img.avito.st/image/1/1.test.sig".to_string()));

        let other = "https://example.com/photo.jpg";
        assert_eq!(build_image_shard_candidates(other), vec![other.to_string()]);
    }

    #[test]
    fn detects_expired_empty_sessid_in_jar() {
        let jar = Jar::default();
        AvitoClient::add_cookie_to_jar(&jar, "sessid", "valid-token", "avito.ru", "/", true);
        assert!(jar.get_all().any(|c| c.name() == "sessid" && !c.value().is_empty()));
        jar.add(
            "sessid=; path=/; expires=Thu, 01-Jan-70 00:00:00 GMT; HttpOnly; Max-Age=0; secure; domain=.avito.ru",
            "https://www.avito.ru",
        );
        assert!(!jar.get_all().any(|c| c.name() == "sessid" && !c.value().is_empty()));
    }
}
