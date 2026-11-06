import React, { useState, useEffect, useRef } from 'react';
import {
  Search,
  X,
  MapPin,
  MapPinOff,
  Check,
  Navigation,
  Clock,
  Truck,
  ShieldCheck,
  ChevronRight
} from 'lucide-react';

import { PROVIDER_COLORS, PROVIDER_NAMES } from './providers';

export default function PvzYandexMapModal({ initialAddress, onSelectPvz, onClose }) {
  const mapContainerRef = useRef(null);
  const mapInstanceRef = useRef(null);
  const clustererRef = useRef(null);
  const selectedMarkRef = useRef(null);
  const requestIdRef = useRef(0);
  const lastLoadRef = useRef({ lat: 0, lon: 0, sLat: 0, sLon: 0, count: 0 });
  const pointsRef = useRef([]);
  const lastDotClickRef = useRef(0);
  const handlePointClickRef = useRef(null);
  const HIT_RADIUS = 16;

  const [searchQuery, setSearchQuery] = useState('');
  const [suggestions, setSuggestions] = useState([]);
  const [activeFilter, setActiveFilter] = useState('all');
  const [points, setPoints] = useState([]);
  const [selectedPoint, setSelectedPoint] = useState(null);
  const [loadingPoints, setLoadingPoints] = useState(false);
  const [loadMessage, setLoadMessage] = useState('');
  const [mapReady, setMapReady] = useState(false);
  const [pointInfo, setPointInfo] = useState({});

  // Initialize Yandex Map
  useEffect(() => {
    let isCancelled = false;

    function initMap() {
      if (!window.ymaps || !mapContainerRef.current) return;

      window.ymaps.ready(() => {
        if (isCancelled || !mapContainerRef.current) return;

        // Clean any existing map instance
        if (mapInstanceRef.current) {
          try {
            mapInstanceRef.current.destroy();
          } catch (e) {}
        }

        const centerCoords = [55.751244, 37.618423]; // Москва — нейтральный центр, пока адрес ПВЗ не известен

        const map = new window.ymaps.Map(
          mapContainerRef.current,
          {
            center: centerCoords,
            zoom: 14,
            controls: ['zoomControl', 'geolocationControl', 'typeSelector']
          },
          {
            searchControlProvider: 'yandex#search'
          }
        );
        mapInstanceRef.current = map;

        // Clusters: neighbouring points collapse into one dot, split into coloured segments by
        // provider and labelled with the number of points inside.
        const ClusterLayout = window.ymaps.templateLayoutFactory.createClass(
          '<div class="avito-cluster"><span class="avito-cluster-count"></span></div>',
          {
            build() {
              ClusterLayout.superclass.build.call(this);
              const root = this.getElement();
              const circle = root.querySelector('.avito-cluster');
              const label = root.querySelector('.avito-cluster-count');
              const objects = (this.getData().properties && this.getData().properties.get('geoObjects')) || [];
              const total = objects.length || this.getData().properties.get('cluster') || 0;

              const counts = new Map();
              objects.forEach((obj) => {
                const color = (obj.properties && obj.properties.get('providerColor')) || '#00aff0';
                counts.set(color, (counts.get(color) || 0) + 1);
              });

              if (counts.size > 1) {
                const sum = [...counts.values()].reduce((a, b) => a + b, 0);
                let passed = 0;
                const stops = [];
                counts.forEach((count, color) => {
                  const from = (passed / sum) * 360;
                  passed += count;
                  const to = (passed / sum) * 360;
                  stops.push(`${color} ${from}deg ${to}deg`);
                });
                circle.style.backgroundImage = `conic-gradient(${stops.join(', ')})`;
              } else {
                circle.style.backgroundColor = counts.keys().next().value || '#00aff0';
              }

              label.textContent = total ? String(total) : '';
            },
            clear() {
              ClusterLayout.superclass.clear.call(this);
            }
          }
        );

        const clusterer = new window.ymaps.Clusterer({
          gridSize: 64,
          groupByCoordinates: false,
          clusterHasBalloon: false,
          clusterOpenBalloonOnClick: false,
          clusterDisableClickZoom: false,
          clusterIconLayout: ClusterLayout,
          clusterIconShape: { type: 'Circle', coordinates: [0, 0], radius: 19 }
        });
        map.geoObjects.add(clusterer);
        clustererRef.current = clusterer;

        // Points come only from Avito's delivery map — clicking empty map must not invent one.
        // Auto-load dynamic points when dragging or zooming map anywhere (debounced)
        let moveDebounceTimer = null;
        const handleViewportChange = () => {
          if (window.__isMapSearching || window.__isSelectingPvz) return;
          clearTimeout(moveDebounceTimer);
          moveDebounceTimer = setTimeout(() => {
            const center = map.getCenter();
            const bounds = map.getBounds();
            if (!center || !bounds) return;
            const sLat = Math.abs(bounds[1][0] - bounds[0][0]);
            const sLon = Math.abs(bounds[1][1] - bounds[0][1]);
            const previous = lastLoadRef.current;
            const sameViewport =
              Math.abs(center[0] - previous.lat) < 0.0005 &&
              Math.abs(center[1] - previous.lon) < 0.0005 &&
              Math.abs(sLat - previous.sLat) < 0.002 &&
              Math.abs(sLon - previous.sLon) < 0.002;
            if (sameViewport) return;
            loadPoints(center[0], center[1], sLat, sLon);
          }, 150);
        };

        map.events.add('actionend', handleViewportChange);
        map.events.add('boundschange', handleViewportChange);

        // Avito-style picking: Yandex hit-tests its own icons in a few pixels only,
        // so the nearest dot within HIT_RADIUS px of the click is chosen manually.
        map.events.add('click', (e) => {
          if (Date.now() - lastDotClickRef.current < 300) return;
          const coords = e.get('coords');
          if (!coords) return;
          // Metres per pixel at the current zoom, so the hit radius is a fixed number of pixels.
          const metresPerPx = (156543.03392 * Math.cos((coords[0] * Math.PI) / 180)) / Math.pow(2, map.getZoom());
          const maxMetres = HIT_RADIUS * metresPerPx;
          const maxLat = maxMetres / 111320;
          const maxLon = maxLat / Math.max(Math.cos((coords[0] * Math.PI) / 180), 0.01);
          let nearest = null;
          let bestDist = Infinity;
          for (const p of pointsRef.current) {
            const dLat = p.lat - coords[0];
            const dLon = p.lon - coords[1];
            if (Math.abs(dLat) > maxLat || Math.abs(dLon) > maxLon) continue;
            const dist = (dLat / maxLat) ** 2 + (dLon / maxLon) ** 2;
            if (dist <= 1 && dist < bestDist) {
              bestDist = dist;
              nearest = p;
            }
          }
          if (handlePointClickRef.current) handlePointClickRef.current(nearest);
        });

        setMapReady(true);
        loadPoints(centerCoords[0], centerCoords[1], 0.04, 0.06);

        if (initialAddress) {
          fetch(`/api/geocode?q=${encodeURIComponent(initialAddress)}`)
            .then((r) => r.json())
            .then((data) => {
              if (data.results && data.results.length > 0) {
                const item = data.results[0];
                map.setCenter([item.lat, item.lon], 14, { duration: 600 });
                loadPoints(item.lat, item.lon);
              }
            })
            .catch(() => {});
        }
      });
    }

    if (window.ymaps) {
      initMap();
    } else {
      const script = document.createElement('script');
      script.src = 'https://api-maps.yandex.ru/2.1/?lang=ru_RU';
      script.type = 'text/javascript';
      script.onload = () => initMap();
      document.head.appendChild(script);
    }

    return () => {
      isCancelled = true;
      if (mapInstanceRef.current) {
        try {
          mapInstanceRef.current.destroy();
        } catch (e) {}
      }
    };
  }, []);

  async function loadPoints(lat, lon, sLat, sLon, attempt = 0) {
    const requestId = ++requestIdRef.current;
    setLoadingPoints(true);
    try {
      let spanL = sLat;
      let spanLn = sLon;
      if (!spanL && mapInstanceRef.current) {
        const b = mapInstanceRef.current.getBounds();
        if (b) {
          spanL = Math.abs(b[1][0] - b[0][0]);
          spanLn = Math.abs(b[1][1] - b[0][1]);
        }
      }
      const url = `/api/pvz-points?lat=${lat}&lon=${lon}&spanLat=${spanL || 0.04}&spanLon=${spanLn || 0.06}`;
      const res = await fetch(url);
      const data = await res.json();

      // A later viewport request has already been issued — drop this outdated answer.
      if (requestId !== requestIdRef.current) return;

      const previous = lastLoadRef.current;
      const nearSameArea =
        Math.abs(lat - previous.lat) < 0.0015 && Math.abs(lon - previous.lon) < 0.0015 && previous.count > 0;
      // Avito occasionally answers an empty list for an area it filled a moment ago; retry once.
      if ((data.points || []).length === 0 && !data.message && nearSameArea && attempt === 0) {
        await new Promise((resolve) => setTimeout(resolve, 400));
        return loadPoints(lat, lon, sLat, sLon, 1);
      }
      if (requestId !== requestIdRef.current) return;

      setLoadMessage(data.message || '');
      if (data.points) {
        lastLoadRef.current = { lat, lon, sLat: spanL || 0.04, sLon: spanLn || 0.06, count: data.points.length };
        setPoints(data.points);
        // Markers are drawn from coordinates alone; addresses arrive for the points on screen list.
        fetchInfos(data.points.slice(0, 30).map((p) => p.id));
        // Nothing is picked automatically: the user chooses a point by clicking it.
        setSelectedPoint((prev) => {
          if (!prev) return null;
          return data.points.some((p) => p.id === prev.id)
            ? data.points.find((p) => p.id === prev.id)
            : null;
        });
      }
    } catch (e) {
      console.error('Error fetching points:', e);
    } finally {
      if (requestId === requestIdRef.current) setLoadingPoints(false);
    }
  }

  async function fetchInfos(ids) {
    if (!ids || ids.length === 0) return {};
    try {
      const res = await fetch(`/api/pvz-info?ids=${encodeURIComponent(ids.join(','))}`);
      const data = await res.json();
      if (data.info) {
        setPointInfo((prev) => ({ ...prev, ...data.info }));
        return data.info;
      }
    } catch (e) {
      console.warn('Address fetch failed:', e);
    }
    return {};
  }

  pointsRef.current = points;
  handlePointClickRef.current = handlePointClick;

  function openBalloon(pt, info) {
    const map = mapInstanceRef.current;
    if (!map || !map.balloon) return;
    const color = PROVIDER_COLORS[pt.provider] || '#00aff0';
    const address = info?.address || 'Загружаю адрес…';
    const schedule = info?.schedule || '';
    map.balloon.open(
      [pt.lat, pt.lon],
      {
        contentHeader: `<span style="color:${color};font-weight:600">${pt.providerName}</span>`,
        contentBody: `<div class="avito-balloon-address">${address}</div>
          ${schedule ? `<div class="avito-balloon-schedule">${schedule}</div>` : ''}
          <button type="button" class="avito-balloon-btn" onclick="window.__choosePvz && window.__choosePvz('${pt.id}')">
            Выбрать пункт
          </button>`
      },
      { closeButton: true }
    );
  }

  function handlePointClick(pt) {
    lastDotClickRef.current = Date.now();
    // Click on empty map, or a second click on the same dot, clears the choice.
    if (!pt || (selectedPoint && selectedPoint.id === pt.id)) {
      setSelectedPoint(null);
      if (mapInstanceRef.current && mapInstanceRef.current.balloon) {
        mapInstanceRef.current.balloon.close();
      }
      return;
    }
    setSelectedPoint(pt);
    if (mapInstanceRef.current) {
      // panTo fires boundschange; the guard keeps the viewport from reloading mid-click.
      window.__isSelectingPvz = true;
      mapInstanceRef.current.panTo([pt.lat, pt.lon], { duration: 250 });
      setTimeout(() => {
        window.__isSelectingPvz = false;
      }, 700);
    }
    const cached = pointInfo[pt.id];
    if (cached) {
      openBalloon(pt, cached);
    } else {
      openBalloon(pt, null);
      fetchInfos([pt.id]).then((info) => openBalloon(pt, info[pt.id]));
    }
  }

  // Every pickup point is a coloured dot; clusters are pie segments of the same colours.
  useEffect(() => {
    if (!mapReady || !window.ymaps || !clustererRef.current) return;
    const clusterer = clustererRef.current;
    clusterer.removeAll();

    window.__selectPvzPoint = (id) => {
      const pt = points.find((p) => p.id === id);
      if (pt) handlePointClick(pt);
    };

    const filtered = points.filter((p) => activeFilter === 'all' || p.provider === activeFilter);
    const layouts = new Map();

    const dotFor = (pt) => {
      if (layouts.has(pt.provider)) return layouts.get(pt.provider);
      const color = PROVIDER_COLORS[pt.provider] || '#00aff0';
      const layout = window.ymaps.templateLayoutFactory.createClass(
        `<div class="avito-pvz-dot" style="--pvz-color:${color}"></div>`
      );
      layouts.set(pt.provider, layout);
      return layout;
    };

    const placemarks = filtered.map((pt) => {
      const info = pointInfo[pt.id];
      const placemark = new window.ymaps.Placemark(
        [pt.lat, pt.lon],
        {
          hintContent: info?.address ? `${pt.providerName}: ${info.address}` : pt.providerName,
          providerColor: PROVIDER_COLORS[pt.provider] || '#00aff0'
        },
        {
          iconLayout: dotFor(pt),
          iconOffset: [-15, -15],
          iconShape: { type: 'Circle', coordinates: [15, 15], radius: 15 }
        }
      );
      placemark.events.add('click', () => handlePointClick(pt));
      return placemark;
    });

    clusterer.add(placemarks);
  }, [mapReady, points, activeFilter, pointInfo]);

  // The chosen point is drawn on top, outside the clusterer, so it never hides inside a cluster.
  useEffect(() => {
    if (!mapReady || !window.ymaps || !mapInstanceRef.current) return;
    if (selectedMarkRef.current) {
      mapInstanceRef.current.geoObjects.remove(selectedMarkRef.current);
      selectedMarkRef.current = null;
    }
    if (!selectedPoint) return;

    const color = PROVIDER_COLORS[selectedPoint.provider] || '#00aff0';
    const layout = window.ymaps.templateLayoutFactory.createClass(
      `<div class="avito-pvz-dot selected" style="--pvz-color:${color}"></div>`
    );
    const placemark = new window.ymaps.Placemark(
      [selectedPoint.lat, selectedPoint.lon],
      { hintContent: selectedPoint.providerName },
      {
        iconLayout: layout,
        iconOffset: [-15, -15],
        iconShape: { type: 'Circle', coordinates: [15, 15], radius: 15 },
        zIndex: 1000
      }
    );
    placemark.events.add('click', () => handlePointClick(selectedPoint));
    mapInstanceRef.current.geoObjects.add(placemark);
    selectedMarkRef.current = placemark;
  }, [mapReady, selectedPoint, pointInfo]);

  // «Выбрать пункт» inside the map balloon.
  useEffect(() => {
    window.__choosePvz = (id) => {
      const pt = points.find((p) => p.id === id);
      if (!pt) return;
      const info = pointInfo[pt.id];
      onSelectPvz({
        address: info?.address || '',
        provider: pt.deliveryCode || pt.provider,
        terminalNumber: pt.terminalNumber || ''
      });
      onClose();
    };
  }, [points, pointInfo]);

  // Geocode search in Yandex Maps
  async function performSearch(queryText) {
    const q = (queryText !== undefined ? queryText : searchQuery || '').trim();
    if (!q || !mapInstanceRef.current) return;

    window.__isMapSearching = true;
    try {
      const res = await fetch(`/api/geocode?q=${encodeURIComponent(q)}`);
      const data = await res.json();
      if (data.results && data.results.length > 0) {
        const item = data.results[0];
        mapInstanceRef.current.setCenter([item.lat, item.lon], 13, { duration: 500 }).then(() => {
          setTimeout(() => {
            window.__isMapSearching = false;
          }, 400);
        });
        loadPoints(item.lat, item.lon, 0.04, 0.06);
      } else {
        window.__isMapSearching = false;
      }
    } catch (e) {
      console.warn('Geocode search error:', e);
      window.__isMapSearching = false;
    }
  }

  async function handleQueryChange(val) {
    setSearchQuery(val);
    if (val.trim().length >= 2) {
      try {
        const res = await fetch(`/api/geocode?q=${encodeURIComponent(val)}`);
        const data = await res.json();
        setSuggestions(data.results || []);
      } catch (e) {
        setSuggestions([]);
      }
    } else {
      setSuggestions([]);
    }
  }

  function handleSearchSubmit(e) {
    if (e && e.preventDefault) e.preventDefault();
    setSuggestions([]);
    const inputVal = document.querySelector('.avito-map-search-input')?.value || searchQuery;
    performSearch(inputVal);
  }

  function handleSelectPoint(pt) {
    setSelectedPoint(pt);
    if (!pointInfo[pt.id]) fetchInfos([pt.id]);
    if (mapInstanceRef.current) {
      // panTo fires boundschange, which would refetch and could replace the selection
      // with whatever the new viewport returns — keep the user's pick intact.
      window.__isSelectingPvz = true;
      mapInstanceRef.current.panTo([pt.lat, pt.lon], { duration: 400 });
      setTimeout(() => {
        window.__isSelectingPvz = false;
      }, 900);
    }
  }

  function handleConfirm() {
    if (!selectedPoint) return;
    onSelectPvz({
      address: pointInfo[selectedPoint.id]?.address || selectedPoint.address || '',
      // Avito orders need its own deliveryCode (five-post, yandex-market-pvz, cdek…).
      provider: selectedPoint.deliveryCode || selectedPoint.provider || 'pochta',
      terminalNumber: selectedPoint.terminalNumber || ''
    });
    onClose();
  }

  const providerChips = [];
  for (const point of points) {
    if (!providerChips.some((chip) => chip.code === point.provider)) {
      providerChips.push({ code: point.provider, name: point.providerName || point.provider });
    }
  }

  const LIST_LIMIT = 30;
  const filteredPoints = points.filter((p) => {
    if (activeFilter === 'all') return true;
    return p.provider === activeFilter;
  });

  return (
    <div className="avito-map-modal-overlay">
      <div className="avito-map-modal-dialog">
        {/* Header */}
        <div className="avito-map-modal-top">
          <div className="avito-modal-heading">Способ доставки</div>
          <button className="avito-map-close-btn" onClick={onClose} title="Закрыть">
            <X size={22} />
          </button>
        </div>

        {/* Content: Split Layout (Left Sidebar + Right Yandex Map) */}
        <div className="avito-map-modal-content">
          {/* Left Panel */}
          <div className="avito-map-sidebar">
            {/* Search Input with Yandex Suggest */}
            <div style={{ position: 'relative' }}>
              <form onSubmit={handleSearchSubmit} className="avito-map-search-form">
                <Search size={16} className="avito-map-search-icon" />
                <input
                  type="text"
                  className="avito-map-search-input"
                  placeholder="Поиск по любому городу или адресу России..."
                  value={searchQuery}
                  onChange={(e) => handleQueryChange(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') handleSearchSubmit(e);
                  }}
                />
                {searchQuery && (
                  <button
                    type="button"
                    className="avito-map-clear-btn"
                    onClick={() => {
                      setSearchQuery('');
                      setSuggestions([]);
                    }}
                  >
                    <X size={14} />
                  </button>
                )}
              </form>

              {/* Yandex Suggest Dropdown */}
              {suggestions.length > 0 && (
                <div className="avito-suggest-dropdown">
                  {suggestions.map((item, idx) => (
                    <div
                      key={idx}
                      className="avito-suggest-item"
                      onClick={() => {
                        const city = (item.name || item.value || '').split(',')[0];
                        setSearchQuery(city);
                        setSuggestions([]);
                        if (item.lat && item.lon && mapInstanceRef.current) {
                          mapInstanceRef.current.setCenter([item.lat, item.lon], 14, { duration: 600 });
                          loadPoints(item.lat, item.lon);
                        } else {
                          performSearch(item.name || item.value);
                        }
                      }}
                    >
                      <Navigation size={13} style={{ minWidth: '13px', color: '#00aff0' }} />
                      <span>{item.name || item.value}</span>
                    </div>
                  ))}
                </div>
              )}
            </div>


            {/* Filter Chips — built from the providers Avito actually returned */}
            <div className="avito-map-filter-chips">
              <button
                className={`avito-chip ${activeFilter === 'all' ? 'active' : ''}`}
                onClick={() => setActiveFilter('all')}
              >
                Все
              </button>
              {providerChips.map((chip) => (
                <button
                  key={chip.code}
                  className={`avito-chip ${activeFilter === chip.code ? 'active' : ''}`}
                  onClick={() => setActiveFilter(chip.code)}
                >
                  {chip.name}
                </button>
              ))}
            </div>
            {filteredPoints.length === 0 ? (
              <div className="avito-empty-pvz-area">
                <MapPinOff size={32} color="#8b949e" />
                <div className="avito-empty-pvz-title">
                  {loadMessage ? 'Нет данных о пунктах выдачи' : 'В этой области нет пунктов выдачи'}
                </div>
                <div className="avito-empty-pvz-desc">
                  {loadMessage ||
                    'Передвиньте карту в населённый пункт или найдите нужный город/улицу в поиске выше.'}
                </div>
              </div>
            ) : (
              <>
                {/* Selected PVZ Card (Avito 1:1) */}
                {selectedPoint && (
                  <div className="avito-active-pvz-card">
                    <div className="avito-active-pvz-address">
                      {pointInfo[selectedPoint.id]?.address || 'Загружаю адрес…'}
                    </div>

                    <div className="avito-active-pvz-provider-row">
                      <span
                        className="avito-provider-badge"
                        style={{ backgroundColor: PROVIDER_COLORS[selectedPoint.provider] || '#00aff0' }}
                      >
                        {PROVIDER_NAMES[selectedPoint.provider] || selectedPoint.provider}
                      </span>
                      <span className="avito-terms-text">
                        {selectedPoint.iconType === 'postamat' ? 'Постамат' : 'Пункт выдачи'}
                      </span>
                    </div>

                    <div className="avito-active-pvz-hours">
                      <Clock size={13} style={{ minWidth: '13px' }} />
                      <span>
                        {pointInfo[selectedPoint.id]?.schedule ||
                          (selectedPoint.iconType === 'postamat' ? 'Постамат' : 'Пункт выдачи')}
                      </span>
                    </div>

                    <div className="avito-active-pvz-feature">
                      <ShieldCheck size={13} style={{ minWidth: '13px', color: '#3fb950' }} />
                      <span>15 минут на проверку товара в пункте выдачи</span>
                    </div>

                    <button
                      type="button"
                      className="avito-btn-select-pvz"
                      onClick={handleConfirm}
                    >
                      <Check size={18} />
                      Выбрать пункт
                    </button>
                  </div>
                )}

                {/* List of Other Nearby Points */}
                <div className="avito-pvz-list-title">
                  Ближайшие пункты выдачи ({Math.min(filteredPoints.length, LIST_LIMIT)}
                  {filteredPoints.length > LIST_LIMIT ? ` из ${filteredPoints.length}` : ''})
                </div>
                <div className="avito-pvz-items-scroll">
                  {filteredPoints.slice(0, LIST_LIMIT).map((pt) => {
                    const isSelected = selectedPoint && selectedPoint.id === pt.id;
                    return (
                      <div
                        key={pt.id}
                        className={`avito-pvz-list-item ${isSelected ? 'selected' : ''}`}
                        onClick={() => handleSelectPoint(pt)}
                      >
                        <div className="avito-list-item-header">
                          <span
                            className="avito-item-bullet"
                            style={{ backgroundColor: PROVIDER_COLORS[pt.provider] || '#00aff0' }}
                          />
                          <span className="avito-item-name">{pt.providerName || PROVIDER_NAMES[pt.provider] || pt.provider}</span>

                        </div>

                        <div className="avito-item-address">{pointInfo[pt.id]?.address || 'Загружаю адрес…'}</div>

                        <div className="avito-item-meta">
                          <span>
                            {pointInfo[pt.id]?.schedule ||
                              (pt.iconType === 'postamat' ? 'Постамат' : 'Пункт выдачи')}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              </>
            )}
          </div>

          {/* Right Yandex Map Container */}
          <div className="avito-map-canvas-area">
            <div ref={mapContainerRef} className="avito-yandex-map-container" />
          </div>
        </div>
      </div>
    </div>
  );
}
