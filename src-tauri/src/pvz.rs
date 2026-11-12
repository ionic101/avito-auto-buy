use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use tokio::sync::RwLock;
use wreq::Client;
use wreq_util::Emulation;

use crate::models::{GeocodeResult, PvzInfo, PvzPoint};

const MAX_PINS: usize = 6000;
const INFO_LIMIT: usize = 40;
const INFO_BATCH: usize = 8;
const POINTS_TTL: Duration = Duration::from_secs(2 * 60);
const INFO_TTL: Duration = Duration::from_secs(24 * 60 * 60);

fn provider_name_of(code: &str) -> &str {
    match code {
        "pochta" => "Почта России",
        "cdek" => "СДЭК",
        "five-post" => "5Post",
        "dpd" => "DPD",
        "yandex-market-pvz" => "Яндекс Доставка",
        "avito-pvz" => "Авито",
        "baikal" => "Байкал Сервис",
        "pecom" => "ПЭК",
        "partners" => "Пункт партнёра",
        "cnc" => "Самовывоз",
        "" => "Пункт выдачи",
        other => other,
    }
}

fn distance_sq(lat: f64, lon: f64, lat2: f64, lon2: f64) -> f64 {
    let d_lat = lat - lat2;
    let d_lon = (lon - lon2) * (lat.to_radians()).cos();
    d_lat * d_lat + d_lon * d_lon
}

struct Cached<T> {
    at: Instant,
    value: T,
}

pub struct PvzService {
    client: Client,
    points_cache: RwLock<HashMap<String, Cached<Vec<PvzPoint>>>>,
    info_cache: RwLock<HashMap<String, Cached<PvzInfo>>>,
    geo_cache: RwLock<HashMap<String, Vec<GeocodeResult>>>,
    rev_cache: RwLock<HashMap<String, String>>,
}

impl PvzService {
    pub fn new() -> Self {
        let client = Client::builder()
            .emulation(Emulation::Chrome136)
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(7))
            .build()
            .expect("Failed to build PvzService HTTP client");
        Self {
            client,
            points_cache: RwLock::new(HashMap::new()),
            info_cache: RwLock::new(HashMap::new()),
            geo_cache: RwLock::new(HashMap::new()),
            rev_cache: RwLock::new(HashMap::new()),
        }
    }

    pub async fn clear_cache(&self) {
        self.points_cache.write().await.clear();
        self.info_cache.write().await.clear();
        self.geo_cache.write().await.clear();
        self.rev_cache.write().await.clear();
    }

    pub async fn fetch_points(
        &self,
        center_lat: f64,
        center_lon: f64,
        span_lat: f64,
        span_lon: f64,
    ) -> Result<Vec<PvzPoint>, String> {
        let key = format!(
            "pts_{:.3}_{:.3}_{:.3}_{:.3}",
            center_lat, center_lon, span_lat, span_lon
        );
        {
            let guard = self.points_cache.read().await;
            if let Some(hit) = guard.get(&key) {
                if hit.at.elapsed() < POINTS_TTL {
                    return Ok(hit.value.clone());
                }
            }
        }

        let top_lat = center_lat + span_lat / 2.0;
        let top_lng = center_lon - span_lon / 2.0;
        let bot_lat = center_lat - span_lat / 2.0;
        let bot_lng = center_lon + span_lon / 2.0;

        let url = format!(
            "https://dostavka.avito.com/api/terminals/list?clusterRadius=65&topLeft%5Blat%5D={:.6}&topLeft%5Blng%5D={:.6}&bottomRight%5Blat%5D={:.6}&bottomRight%5Blng%5D={:.6}&extraParameters%5BuserType%5D=buyer",
            top_lat, top_lng, bot_lat, bot_lng
        );

        let resp = self
            .client
            .get(&url)
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "ru-RU,ru;q=0.9")
            .send()
            .await
            .map_err(|e| format!("PVZ list network error: {e}"))?;

        let status = resp.status().as_u16();
        let text = resp.text().await.unwrap_or_default();
        if status >= 400 {
            return Err(format!("HTTP_{status}: {}", text.chars().take(200).collect::<String>()));
        }

        let json: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("PVZ JSON parse error: {e}"))?;
        let empty = Vec::new();
        let pins = json
            .get("result")
            .and_then(|r| r.get("pins"))
            .and_then(|p| p.as_array())
            .unwrap_or(&empty);

        let mut seen = HashSet::new();
        let mut with_dist: Vec<(f64, PvzPoint)> = Vec::new();

        for pin in pins {
            let service_id = pin
                .get("parameters")
                .and_then(|p| p.get("serviceIds"))
                .and_then(|s| s.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let lat = pin.get("coordinates").and_then(|c| c.get("lat")).and_then(|v| v.as_f64());
            let lon = pin.get("coordinates").and_then(|c| c.get("lng")).and_then(|v| v.as_f64());
            let (Some(lat), Some(lon)) = (lat, lon) else {
                continue;
            };
            if service_id.is_empty() || !seen.insert(service_id.to_string()) {
                continue;
            }
            let mut parts = service_id.splitn(2, ':');
            let terminal_number = parts.next().unwrap_or("").to_string();
            let delivery_code = parts.next().unwrap_or("").to_string();
            let provider_name = provider_name_of(&delivery_code).to_string();
            let hint = pin
                .get("hint")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| provider_name.clone());
            let icon_type = pin
                .get("iconType")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            with_dist.push((
                distance_sq(center_lat, center_lon, lat, lon),
                PvzPoint {
                    id: service_id.to_string(),
                    name: hint,
                    provider: delivery_code.clone(),
                    provider_name,
                    delivery_code,
                    terminal_number,
                    lat,
                    lon,
                    icon_type,
                },
            ));
            if with_dist.len() >= MAX_PINS {
                break;
            }
        }

        with_dist.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let points: Vec<PvzPoint> = with_dist.into_iter().map(|(_, p)| p).collect();

        {
            let mut guard = self.points_cache.write().await;
            guard.insert(
                key,
                Cached {
                    at: Instant::now(),
                    value: points.clone(),
                },
            );
        }

        Ok(points)
    }

    pub async fn fetch_infos(&self, service_ids: Vec<String>) -> HashMap<String, PvzInfo> {
        let mut unique = Vec::new();
        let mut seen = HashSet::new();
        for id in service_ids {
            if !id.is_empty() && seen.insert(id.clone()) {
                unique.push(id);
                if unique.len() >= INFO_LIMIT {
                    break;
                }
            }
        }

        let mut result = HashMap::new();
        let mut missing = Vec::new();

        {
            let guard = self.info_cache.read().await;
            for id in unique {
                if let Some(hit) = guard.get(&id) {
                    if hit.at.elapsed() < INFO_TTL {
                        result.insert(id, hit.value.clone());
                        continue;
                    }
                }
                missing.push(id);
            }
        }

        for chunk in missing.chunks(INFO_BATCH) {
            let futs = chunk.iter().map(|id| {
                let id_owned = id.clone();
                let client = self.client.clone();
                async move {
                    let encoded = url::form_urlencoded::byte_serialize(id_owned.as_bytes())
                        .collect::<String>();
                    let url = format!(
                        "https://dostavka.avito.com/api/terminals/info?pinParameters%5BserviceIds%5D%5B0%5D={encoded}"
                    );
                    let resp = client
                        .get(&url)
                        .header("Accept", "application/json, text/plain, */*")
                        .header("Accept-Language", "ru-RU,ru;q=0.9")
                        .send()
                        .await
                        .ok()?;
                    if !resp.status().is_success() {
                        return None;
                    }
                    let json: serde_json::Value = resp.json().await.ok()?;
                    let info = json.get("result")?;
                    let service = info
                        .get("services")
                        .and_then(|s| s.as_array())
                        .and_then(|a| a.first());
                    let coords = info.get("coordinates");
                    let lat = coords.and_then(|c| c.get("lat")).and_then(|v| v.as_f64());
                    let lon = coords.and_then(|c| c.get("lng")).and_then(|v| v.as_f64());
                    let val = PvzInfo {
                        address: info
                            .get("address")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: service
                            .and_then(|s| s.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        schedule: service
                            .and_then(|s| s.get("workSchedule"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        lat,
                        lon,
                    };
                    Some((id_owned, val))
                }
            });

            let batch_res = futures::future::join_all(futs).await;
            let mut guard = self.info_cache.write().await;
            for entry in batch_res.into_iter().flatten() {
                guard.insert(
                    entry.0.clone(),
                    Cached {
                        at: Instant::now(),
                        value: entry.1.clone(),
                    },
                );
                result.insert(entry.0, entry.1);
            }
        }

        result
    }

    pub async fn geocode(&self, query: &str) -> Vec<GeocodeResult> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let cache_key = q.to_lowercase();
        {
            let guard = self.geo_cache.read().await;
            if let Some(hit) = guard.get(&cache_key) {
                return hit.clone();
            }
        }

        let Some(mut results) = self.query_nominatim(q).await else {
            return Vec::new();
        };
        if results.is_empty() {
            let norm = normalize_ru_address(q);
            if !norm.is_empty() && norm.to_lowercase() != cache_key {
                if let Some(norm_res) = self.query_nominatim(&norm).await {
                    results = norm_res;
                }
            }
        }

        let mut guard = self.geo_cache.write().await;
        guard.insert(cache_key, results.clone());
        results
    }

    async fn query_nominatim(&self, q: &str) -> Option<Vec<GeocodeResult>> {
        let encoded = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
        let url = format!(
            "https://nominatim.openstreetmap.org/search?q={encoded}&format=json&addressdetails=1&limit=6&countrycodes=ru"
        );

        let resp = self
            .client
            .get(&url)
            .header("User-Agent", "AvitoAutoBuy-PvzService/2.0 (Windows NT 10.0; Win64; x64)")
            .header("Accept-Language", "ru")
            .send()
            .await
            .ok()?;

        let list = resp.json::<Vec<serde_json::Value>>().await.ok()?;
        let mut results = Vec::new();
        for item in list {
            let lat = item
                .get("lat")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok());
            let lon = item
                .get("lon")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok());
            let (Some(lat), Some(lon)) = (lat, lon) else {
                continue;
            };
            let addr = item.get("address");
            let full_name = item
                .get("display_name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let fallback = full_name.split(',').next().unwrap_or("").trim().to_string();
            let city = pick_first(addr, &["city", "town", "village", "hamlet"]);
            let city_or_county = if !city.is_empty() {
                city.clone()
            } else {
                pick_first(addr, &["county"])
            };
            let road = pick_first(addr, &["road", "pedestrian", "square"]);
            let house = pick_first(addr, &["house_number"]);
            let parts: Vec<String> = [city_or_county, road, house]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect();
            let name = if parts.is_empty() { fallback } else { parts.join(", ") };

            results.push(GeocodeResult {
                name,
                full_name,
                lat,
                lon,
                city,
            });
        }
        Some(results)
    }

    pub async fn reverse_geocode(&self, lat: f64, lon: f64) -> String {
        let key = format!("{:.3}_{:.3}", lat, lon);
        {
            let guard = self.rev_cache.read().await;
            if let Some(hit) = guard.get(&key) {
                return hit.clone();
            }
        }
        let url = format!(
            "https://nominatim.openstreetmap.org/reverse?lat={lat}&lon={lon}&format=json&addressdetails=1&zoom=18"
        );
        let Ok(resp) = self
            .client
            .get(&url)
            .header("User-Agent", "AvitoAutoBuy-PvzService/2.0 (Windows NT 10.0; Win64; x64)")
            .header("Accept-Language", "ru")
            .send()
            .await
        else {
            return String::new();
        };
        let Ok(data) = resp.json::<serde_json::Value>().await else {
            return String::new();
        };
        let addr = data.get("address");
        let city = pick_first(addr, &["city", "town", "village", "hamlet", "county"]);
        let road = pick_first(addr, &["road", "pedestrian", "square"]);
        let house = pick_first(addr, &["house_number"]);
        let res = [city, road, house]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let mut guard = self.rev_cache.write().await;
        guard.insert(key, res.clone());
        res
    }
}

fn pick_first(obj: Option<&serde_json::Value>, keys: &[&str]) -> String {
    let Some(map) = obj else {
        return String::new();
    };
    for k in keys {
        if let Some(v) = map.get(*k).and_then(|x| x.as_str()) {
            if !v.trim().is_empty() {
                return v.trim().to_string();
            }
        }
    }
    String::new()
}

pub(crate) fn normalize_ru_address(raw: &str) -> String {
    const FIAS_TOKENS: &[&str] = &[
        "г", "гор", "ул", "пер", "пр-кт", "просп", "пр", "ш", "б-р", "бул", "наб", "пл",
        "д", "к", "корп", "стр", "с", "пом", "оф", "пос", "пгт", "снт", "мкр",
    ];
    let mut parts: Vec<String> = raw
        .split(',')
        .filter_map(|seg| {
            let tokens: Vec<String> = seg
                .replace('.', " ")
                .split_whitespace()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if tokens.is_empty() {
                return None;
            }
            let mut start = 0usize;
            let mut end = tokens.len();
            while start < end && FIAS_TOKENS.contains(&tokens[start].to_lowercase().as_str()) {
                start += 1;
            }
            while end > start && FIAS_TOKENS.contains(&tokens[end - 1].to_lowercase().as_str()) {
                end -= 1;
            }
            if start >= end {
                return None;
            }
            let cleaned = tokens[start..end].join(" ");
            if cleaned.eq_ignore_ascii_case("россия") || cleaned.to_lowercase() == "россия" {
                return None;
            }
            Some(cleaned)
        })
        .collect();

    if parts.iter().any(|p| p.to_lowercase() == "москва") {
        parts.retain(|p| p.to_lowercase() != "московская область");
    }
    if parts.iter().any(|p| p.to_lowercase() == "санкт-петербург") {
        parts.retain(|p| p.to_lowercase() != "ленинградская область");
    }

    parts.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_avito_fias_addresses() {
        assert_eq!(
            normalize_ru_address("Москва г, Земляной Вал ул, 33"),
            "Москва, Земляной Вал, 33"
        );
        assert_eq!(
            normalize_ru_address("Россия,Московская область,Москва,пер. Малый Златоустинский, 6с1А"),
            "Москва, Малый Златоустинский, 6с1А"
        );
    }
}
