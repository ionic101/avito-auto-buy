use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Recipient {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickupPoint {
    #[serde(default)]
    pub address: String,
    #[serde(default = "default_provider")]
    pub provider: String,
    #[serde(default)]
    pub terminal_number: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
}

fn default_provider() -> String {
    "pochta".to_string()
}

impl Default for PickupPoint {
    fn default() -> Self {
        Self {
            address: String::new(),
            provider: default_provider(),
            terminal_number: String::new(),
            lat: None,
            lon: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PvzMode {
    Manual,
    Auto,
}

impl Default for PvzMode {
    fn default() -> Self {
        Self::Manual
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PvzAutoCriterion {
    BestPrice,
    Fastest,
    Default,
}

impl Default for PvzAutoCriterion {
    fn default() -> Self {
        Self::BestPrice
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryAddress {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i64>,
    #[serde(default)]
    pub address_text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub recipient: Recipient,
    #[serde(default)]
    pub pvz_mode: PvzMode,
    #[serde(default)]
    pub pvz_criterion: PvzAutoCriterion,
    #[serde(default)]
    pub pickup_point: PickupPoint,
    #[serde(default)]
    pub delivery_address: DeliveryAddress,
}

impl Settings {
    pub fn is_valid(&self) -> bool {
        let recipient_ok = !self.recipient.name.trim().is_empty()
            && !self.recipient.phone.trim().is_empty()
            && !self.recipient.email.trim().is_empty();
        if !recipient_ok {
            return false;
        }
        match self.pvz_mode {
            PvzMode::Manual => !self.pickup_point.address.trim().is_empty(),
            PvzMode::Auto => {
                self.delivery_address.id.is_some()
                    || !self.delivery_address.address_text.trim().is_empty()
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvitoAddressItem {
    pub id: i64,
    pub is_default: bool,
    pub location: String,
    pub house: String,
    pub full_text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvitoAddressListResponse {
    pub geo_session_id: String,
    pub is_add_available: bool,
    pub list: Vec<AvitoAddressItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    #[serde(default = "default_domain")]
    pub domain: String,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default = "default_true")]
    pub secure: bool,
    #[serde(default)]
    pub http_only: bool,
}

fn default_domain() -> String {
    ".avito.ru".to_string()
}
fn default_path() -> String {
    "/".to_string()
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserInfo {
    pub id: Option<i64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar: String,
    #[serde(default)]
    pub phone: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SessionData {
    #[serde(default)]
    pub cookies: Vec<StoredCookie>,
    pub user: Option<UserInfo>,
    #[serde(default)]
    pub saved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatusPayload {
    pub state: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<UserInfo>,
    #[serde(default)]
    pub expired: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ItemInfo {
    pub url: String,
    pub title: String,
    pub price_text: String,
    pub price_num: Option<i64>,
    pub image: Option<String>,
    #[serde(default)]
    pub params: Vec<String>,
    pub is_delivery_supported: bool,
    #[serde(default)]
    pub no_stock: bool,
    #[serde(default)]
    pub not_found: bool,
    #[serde(default)]
    pub via_proxy: Option<String>,
    #[serde(default)]
    pub queue_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    #[serde(default)]
    pub position: u32,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub queue_id: Option<String>,
    #[serde(default)]
    pub queue_state: Option<String>,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub price_text: String,
    pub price_num: Option<i64>,
    pub image: Option<String>,
    #[serde(default)]
    pub params: Vec<String>,
    pub scheduled_at: String,
    pub status: String,
    pub error_message: Option<String>,
    pub order_number: Option<String>,
    pub payment_amount: Option<String>,
    pub qr_code: Option<String>,
    #[serde(default)]
    pub logs: Vec<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    Hybrid,
    ProxyFirst,
    DirectOnly,
}

impl Default for ProxyMode {
    fn default() -> Self {
        Self::Hybrid
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProxyEntry {
    pub url: String,
    pub source: String,
    pub latency_ms: u64,
    #[serde(default)]
    pub is_custom: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProxyStats {
    pub mode: ProxyMode,
    pub total_found: usize,
    pub working_count: usize,
    pub failed_count: usize,
    pub checking: bool,
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub custom_proxies: Vec<String>,
    #[serde(default)]
    pub working_proxies: Vec<ProxyEntry>,
    #[serde(default)]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PersistedProxyState {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default)]
    pub custom_proxies: Vec<String>,
    #[serde(default)]
    pub working_proxies: Vec<ProxyEntry>,
    #[serde(default)]
    pub total_found: usize,
    #[serde(default)]
    pub failed_count: usize,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PvzPoint {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub provider_name: String,
    pub delivery_code: String,
    pub terminal_number: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub icon_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PvzInfo {
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub schedule: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeocodeResult {
    pub name: String,
    pub full_name: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub city: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBootstrapPayload {
    pub theme: AppTheme,
    pub authenticated: bool,
    pub user: Option<UserInfo>,
    pub auth: AuthStatusPayload,
    pub settings: Settings,
    pub settings_valid: bool,
    pub tasks: Vec<Task>,
    pub proxy_stats: ProxyStats,
    pub data_dir: String,
    pub log_path: String,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub git_hash: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AppTheme {
    #[default]
    Dark,
    Light,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_manual_and_auto_pvz_settings() {
        let mut s = Settings::default();
        s.recipient = Recipient {
            name: "Иван".to_string(),
            phone: "+79990001122".to_string(),
            email: "a@b.ru".to_string(),
        };
        assert!(!s.is_valid());
        s.pickup_point.address = "Киров, Спасская 43".to_string();
        assert!(s.is_valid());

        s.pvz_mode = PvzMode::Auto;
        s.pickup_point.address.clear();
        assert!(!s.is_valid());

        s.delivery_address.id = Some(44127697);
        assert!(s.is_valid());
    }
}
