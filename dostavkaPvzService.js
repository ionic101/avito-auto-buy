const https = require('https');

// Pickup points come from Avito's public delivery site (dostavka.avito.com): it serves the very
// same terminal registry as the checkout map, but without a session — so the map keeps working
// even when avito.ru's own /web/2/delivery endpoints answer 401 or 429.
const HOST = 'dostavka.avito.com';
const UA =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

// deliveryCode of the terminal (the part after ':' in serviceIds) → label shown to the user.
const PROVIDERS = {
  pochta: 'Почта России',
  cdek: 'СДЭК',
  'five-post': '5Post',
  dpd: 'DPD',
  'yandex-market-pvz': 'Яндекс Доставка',
  'avito-pvz': 'Авито',
  baikal: 'Байкал Сервис',
  pecom: 'ПЭК',
  partners: 'Пункт партнёра',
  cnc: 'Самовывоз'
};

const MAX_PINS = 6000;
const INFO_LIMIT = 40;
const INFO_BATCH = 8;

const cache = new Map();

function cacheGet(key, ttlMs) {
  const hit = cache.get(key);
  if (!hit) return null;
  if (Date.now() - hit.at > ttlMs) {
    cache.delete(key);
    return null;
  }
  return hit.value;
}

function cacheSet(key, value) {
  cache.set(key, { at: Date.now(), value });
}

function requestJson(pathAndQuery) {
  return new Promise((resolve, reject) => {
    const req = https.get(
      {
        hostname: HOST,
        path: pathAndQuery,
        timeout: 15000,
        headers: {
          'User-Agent': UA,
          Accept: 'application/json, text/plain, */*',
          'Accept-Language': 'ru-RU,ru;q=0.9'
        }
      },
      (res) => {
        let raw = '';
        res.setEncoding('utf8');
        res.on('data', (chunk) => (raw += chunk));
        res.on('end', () => {
          if (res.statusCode >= 400) {
            return reject(new Error(`HTTP_${res.statusCode}: ${raw.slice(0, 200)}`));
          }
          try {
            resolve(JSON.parse(raw));
          } catch (err) {
            reject(new Error(`BAD_JSON: ${raw.slice(0, 200)}`));
          }
        });
      }
    );
    req.on('timeout', () => req.destroy(new Error('TIMEOUT')));
    req.on('error', reject);
  });
}

// '119285:pochta' → { terminalNumber: '119285', deliveryCode: 'pochta' }
function splitServiceId(serviceId) {
  const [terminalNumber = '', deliveryCode = ''] = String(serviceId).split(':');
  return { terminalNumber, deliveryCode };
}

function providerNameOf(deliveryCode) {
  return PROVIDERS[deliveryCode] || deliveryCode || 'Пункт выдачи';
}

function distanceSq(lat, lon, lat2, lon2) {
  const dLat = lat - lat2;
  const dLon = (lon - lon2) * Math.cos((lat * Math.PI) / 180);
  return dLat * dLat + dLon * dLon;
}

// The list call is cheap (one request per viewport) but carries no addresses, so markers can be
// drawn immediately and addresses arrive separately for the points the user actually looks at.
async function fetchPoints({ centerLat, centerLon, spanLat = 0.04, spanLon = 0.06 }) {
  const key = `pts_${centerLat.toFixed(3)}_${centerLon.toFixed(3)}_${spanLat.toFixed(3)}_${spanLon.toFixed(3)}`;
  const cached = cacheGet(key, 2 * 60 * 1000);
  if (cached) return cached;

  const query = [
    'clusterRadius=65',
    `topLeft%5Blat%5D=${(centerLat + spanLat / 2).toFixed(6)}`,
    `topLeft%5Blng%5D=${(centerLon - spanLon / 2).toFixed(6)}`,
    `bottomRight%5Blat%5D=${(centerLat - spanLat / 2).toFixed(6)}`,
    `bottomRight%5Blng%5D=${(centerLon + spanLon / 2).toFixed(6)}`,
    'extraParameters%5BuserType%5D=buyer'
  ].join('&');

  const data = await requestJson(`/api/terminals/list?${query}`);
  const pins = Array.isArray(data?.result?.pins) ? data.result.pins : [];

  const points = [];
  const seen = new Set();
  for (const pin of pins) {
    const serviceId = pin?.parameters?.serviceIds?.[0];
    const lat = pin?.coordinates?.lat;
    const lon = pin?.coordinates?.lng;
    if (!serviceId || !Number.isFinite(lat) || !Number.isFinite(lon) || seen.has(serviceId)) continue;
    seen.add(serviceId);
    const ids = splitServiceId(serviceId);
    points.push({
      id: serviceId,
      name: pin?.hint || providerNameOf(ids.deliveryCode),
      provider: ids.deliveryCode,
      providerName: providerNameOf(ids.deliveryCode),
      deliveryCode: ids.deliveryCode,
      terminalNumber: ids.terminalNumber,
      lat,
      lon,
      iconType: pin?.iconType || '',
      distance: distanceSq(centerLat, centerLon, lat, lon)
    });
    if (points.length >= MAX_PINS) break;
  }

  points.sort((a, b) => a.distance - b.distance);
  points.forEach((point) => delete point.distance);

  const result = { points, total: points.length };
  cacheSet(key, result);
  return result;
}

// Addresses and opening hours for concrete terminals, cached for a day.
async function fetchInfos(serviceIds) {
  const ids = [...new Set(serviceIds)].slice(0, INFO_LIMIT);
  const result = {};
  const missing = [];

  for (const id of ids) {
    const cached = cacheGet(`info_${id}`, 24 * 60 * 60 * 1000);
    if (cached) result[id] = cached;
    else missing.push(id);
  }

  for (let i = 0; i < missing.length; i += INFO_BATCH) {
    const batch = missing.slice(i, i + INFO_BATCH);
    const fetched = await Promise.all(
      batch.map(async (id) => {
        try {
          const data = await requestJson(
            `/api/terminals/info?pinParameters%5BserviceIds%5D%5B0%5D=${encodeURIComponent(id)}`
          );
          const info = data?.result || {};
          const service = Array.isArray(info.services) ? info.services[0] : null;
          const value = {
            address: info.address || '',
            name: service?.name || '',
            schedule: service?.workSchedule || ''
          };
          cacheSet(`info_${id}`, value);
          return [id, value];
        } catch (err) {
          return [id, null];
        }
      })
    );
    fetched.forEach(([id, value]) => {
      if (value) result[id] = value;
    });
  }

  return result;
}

module.exports = { fetchPoints, fetchInfos };
