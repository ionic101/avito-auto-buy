const https = require('https');

// Geocoding for the city search box. Pickup points themselves come from Avito
// (see avitoPvzService.js) — invented addresses are never produced here.
const cache = new Map();

const NOMINATIM_UA = 'AvitoAutoBuy-PvzService/2.0 (Windows NT 10.0; Win64; x64)';

function fetchJson(url) {
  return new Promise((resolve, reject) => {
    https
      .get(url, { headers: { 'User-Agent': NOMINATIM_UA, 'Accept-Language': 'ru' } }, (res) => {
        let data = '';
        res.on('data', (chunk) => (data += chunk));
        res.on('end', () => {
          try {
            resolve(JSON.parse(data));
          } catch (err) {
            reject(err);
          }
        });
      })
      .on('error', reject);
  });
}

function describe(address, fallback) {
  const city = address.city || address.town || address.village || address.hamlet || address.county || '';
  const road = address.road || address.pedestrian || address.square || '';
  const house = address.house_number || '';
  const parts = [];
  if (city) parts.push(city);
  if (road) parts.push(road);
  if (house) parts.push(house);
  return parts.join(', ') || fallback;
}

// Geocode a city or address query.
async function geocode(query) {
  if (!query || !query.trim()) return [];
  const cacheKey = `geo_${query.trim().toLowerCase()}`;
  if (cache.has(cacheKey)) return cache.get(cacheKey);

  const url = `https://nominatim.openstreetmap.org/search?q=${encodeURIComponent(
    query.trim()
  )}&format=json&addressdetails=1&limit=6&countrycodes=ru`;

  try {
    const list = await fetchJson(url);
    const results = (Array.isArray(list) ? list : []).map((item) => {
      const address = item.address || {};
      const name = describe(address, String(item.display_name || '').split(',')[0]);
      return {
        name,
        fullName: item.display_name,
        lat: parseFloat(item.lat),
        lon: parseFloat(item.lon),
        city: address.city || address.town || address.village || address.hamlet || ''
      };
    });
    cache.set(cacheKey, results);
    return results;
  } catch (err) {
    console.warn('Geocoding error:', err.message);
    return [];
  }
}

// Reverse geocode coordinates into a human readable address.
async function reverseGeocode(lat, lon) {
  const cacheKey = `rev_${lat.toFixed(3)}_${lon.toFixed(3)}`;
  if (cache.has(cacheKey)) return cache.get(cacheKey);

  const url = `https://nominatim.openstreetmap.org/reverse?lat=${lat}&lon=${lon}&format=json&addressdetails=1&zoom=18`;
  try {
    const data = await fetchJson(url);
    const address = describe(data.address || {}, '');
    cache.set(cacheKey, address);
    return address;
  } catch (err) {
    console.warn('Reverse geocoding error:', err.message);
    return '';
  }
}

module.exports = { geocode, reverseGeocode };
