# AvitoAutoBuy

Десктопное Windows-приложение на **Tauri v2 + Rust (`wreq`) + React** для планирования и автоматического оформления закупок на Авито с доставкой в ПВЗ и автооплатой Авито Кошельком.

## Архитектура

- **Frontend (`frontend/`)**: React + Vite, общается с нативным слоем напрямую через Tauri IPC (`invoke` / `listen`) без локального веб-сервера.
- **Native Backend (`src-tauri/`)**:
  - `avito_client.rs` — прямой HTTP/2-клиент на `wreq` (`Chrome136` TLS/JA3/HTTP2 fingerprint), автоматический решатель QRATOR `439` (`firewallPow`), изоляция auth-cookies (`sessid`/`rt`), парсинг SSR `__staticRouterHydrationData` и HTML (`scraper`), проверка объявлений и дожим преддроповых лотов.
  - `checkout.rs` — оформление и автоматическая оплата заказа Авито Кошельком (`delivery/order/checkout` с расчётом под выбранный ПВЗ или критерий `Лучшая цена` / `Самый быстрый` / `По умолчанию`, дожим до 10 секунд → `order/create` (`paymentMethodId: 8`, `paymentFlow: "wallet"`) → опрос `wallet/payment/{externalID}/status` → проверка `web/2/order/success?paymentMethodId=8` для точной суммы и статуса «Оплачено»).
  - `scheduler.rs` — миллисекундный планировщик (`tokio::time::sleep_until`), прогрев TLS/сессии за 8 секунд до старта (`T-8s`) и загрузка/обновление пула прокси за 12 минут до старта.
  - `proxy.rs` — гибридный менеджер пользовательских прокси (прямые запросы, авто-переключение при `429/403`, поддержка `hybrid`, `proxy_first`, `direct_only`, ввод своих HTTP/HTTPS/SOCKS5-прокси с проверкой на `/moskva` + `/web/1/profile/short`).
  - `auth.rs` — встроенное изолированное окно входа WebView2 (`avito_login`) с перехватом httpOnly `sessid` и автозакрытием.
  - `pvz.rs` + `AddressSettingsPage.jsx` — карта ПВЗ из `dostavka.avito.com` и отдельная страница выбора/удаления сохранённых адресов Авито (`/web/1/addresses`, `/web/1/addresses/set-default`, `/web/1/addresses/delete`).
  - `storage.rs` + `logger.rs` — хранение состояния (`tasks.json`, `settings.json`, `avito_session.json`, `proxy_state.json`) и полных логов работы (`app.log`, ротация 5 МБ) в `%APPDATA%\AvitoAutoBuy`.

## Возможности

- Планирование покупки с точностью **до секунды** (`YYYY-MM-DD HH:MM:SS`).
- Возможность запланировать товар, которого сейчас нет в наличии (`noStock` предупреждение перед преддропом) и автоматический повтор `delivery/order/checkout` с нарастающей задержкой до 10 секунд на старте.
- Модальное окно **«Прокси»** в шапке: ввод своих прокси (`http://`, `socks5://`, `ip:port:user:pass`, поддержка диапазона портов вроде `:10000-10999` до 2000 портов на строку), динамическая статистика проверки каждые 0.5 с, выбор режима (`Гибридный`, `Сначала прокси`, `Только напрямую`).
- Два режима выбора ПВЗ в настройках: **«Зафиксировать на карте»** (интерактивная карта Яндекс Карт 2.1 с кластеризацией) или **«Автовыбор Авито»** по критерию (`Лучшая цена`, `Самый быстрый`, `По умолчанию Авито`) относительно выбранного адреса на отдельной странице адресов.
- Автоматическая оплата балансом **Авито Кошелька** с подтверждением фактического статуса «Оплачено» и суммы списания, а также запись всех HTTP/ошибочных логов в `%APPDATA%\AvitoAutoBuy\app.log`.
- Вход в аккаунт Авито через изолированное окно WebView2 внутри приложения.
## Разработка и сборка

```bash
cd frontend && npm install && cd ..
npm install
npm run tauri:dev
npm run tauri:build
```

Предварительные требования для сборки Rust-части на Windows: Rust toolchain, LLVM (`LIBCLANG_PATH`), NASM и CMake (Visual Studio Build Tools).
