export const PROVIDER_NAMES = {
  pochta: 'Почта России',
  cdek: 'СДЭК',
  '5post': '5Post',
  dpd: 'DPD',
  yandex: 'Яндекс Доставка',
  boxberry: 'Boxberry',
  avito: 'Авито',
  partners: 'Пункт партнёра',
  cnc: 'Самовывоз',
  'five-post': '5Post',
  'yandex-market-pvz': 'Яндекс Доставка',
  'avito-pvz': 'Авито',
  baikal: 'Байкал Сервис',
  pecom: 'ПЭК'
};

export const PROVIDER_COLORS = {
  pochta: '#0055a5',
  cdek: '#00aa4f',
  '5post': '#ff5a00',
  dpd: '#dc0032',
  yandex: '#fc3f1d',
  boxberry: '#c8102e',
  avito: '#00aff0',
  partners: '#8e44ad',
  cnc: '#6b7280',
  'five-post': '#ff5a00',
  'yandex-market-pvz': '#fc3f1d',
  'avito-pvz': '#00aff0',
  baikal: '#0b7d3e',
  pecom: '#e30613'
};

export function providerName(code) {
  return PROVIDER_NAMES[code] || code || '—';
}

export function providerColor(code) {
  return PROVIDER_COLORS[code] || '#00aff0';
}
