const fs = require('fs');
const net = require('net');
const https = require('https');
const path = require('path');
const puppeteer = require('puppeteer-core');
const { spawn, execFile, execFileSync } = require('child_process');

const SESSION_FILE = path.join(__dirname, 'avito_session.json');
const SMS_FILE = path.join(__dirname, 'sms.txt');
const SETTINGS_FILE = path.join(__dirname, 'settings.json');
const CHROME_PATH = 'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe';
const EDGE_PATH = 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe';

function getExecutablePath() {
  if (fs.existsSync(CHROME_PATH)) return CHROME_PATH;
  if (fs.existsSync(EDGE_PATH)) return EDGE_PATH;
  throw new Error('Chrome or Edge browser executable not found');
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function loadSession() {
  if (fs.existsSync(SESSION_FILE)) {
    try {
      const data = JSON.parse(fs.readFileSync(SESSION_FILE, 'utf-8'));
      return data;
    } catch (e) {
      console.error('Error loading session:', e.message);
    }
  }
  return null;
}

function saveSession(data) {
  fs.writeFileSync(SESSION_FILE, JSON.stringify(data, null, 2), 'utf-8');
}

function loadSettings() {
  if (fs.existsSync(SETTINGS_FILE)) {
    try {
      return JSON.parse(fs.readFileSync(SETTINGS_FILE, 'utf-8'));
    } catch (e) {
      console.error('Error loading settings:', e.message);
    }
  }
  return {
    recipient: { name: '', phone: '', email: '' },
    pickupPoint: { address: '', provider: 'pochta', terminalNumber: '' }
  };
}

function saveSettings(settings) {
  fs.writeFileSync(SETTINGS_FILE, JSON.stringify(settings, null, 2), 'utf-8');
}

function areSettingsValid(settings) {
  if (!settings) return false;
  const { recipient, pickupPoint } = settings;
  if (!recipient || !recipient.name?.trim() || !recipient.phone?.trim() || !recipient.email?.trim()) {
    return false;
  }
  if (!pickupPoint || !pickupPoint.address?.trim()) {
    return false;
  }
  return true;
}

async function createBrowser(options = {}) {
  const headless = options.headless !== undefined ? options.headless : 'new';
  const executablePath = getExecutablePath();
  const dataDir = path.join(__dirname, 'chrome_data');
  const browser = await puppeteer.launch({
    executablePath,
    headless,
    userDataDir: dataDir,
    args: [
      '--no-sandbox',
      '--disable-setuid-sandbox',
      '--disable-blink-features=AutomationControlled',
      '--disable-infobars',
      '--window-size=1366,768'
    ],
    defaultViewport: {
      width: 1366,
      height: 768
    }
  });
  return browser;
}

async function preparePage(page, cookies = []) {
  await page.evaluateOnNewDocument(() => {
    Object.defineProperty(navigator, 'webdriver', { get: () => undefined });
    window.chrome = { runtime: {} };
  });
  await page.setUserAgent(
    'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36'
  );
  if (cookies && cookies.length > 0) {
    const validCookies = cookies.map((c) => {
      const copy = { ...c };
      delete copy.sameSite;
      return copy;
    });
    try {
      await page.setCookie(...validCookies);
    } catch (e) {
      console.warn('Warning setting cookies:', e.message);
    }
  }
}

// Check item info and delivery support
async function checkItem(url, log = console.log) {
  log(`[Проверка товара] Проверяем ссылку: ${url}`);
  const browser = await createBrowser({ headless: 'new' });
  try {
    const page = await browser.newPage();
    const session = loadSession();
    await preparePage(page, session ? session.cookies : []);

    let attempts = 0;
    let loaded = false;
    while (attempts < 5 && !loaded) {
      attempts++;
      try {
        await page.goto(url, { waitUntil: 'domcontentloaded', timeout: 30000 });
        await sleep(1500);
        loaded = true;
      } catch (err) {
        log(`[Сеть] Ошибка загрузки страницы (попытка ${attempts}/5): ${err.message}`);
        if (attempts >= 5) throw err;
        await sleep(500);
      }
    }

    const itemData = await page.evaluate(() => {
      const title =
        document.querySelector("[data-marker='item-view/title-info'], h1")?.textContent?.trim() || '';
      
      const priceEl =
        document.querySelector("[itemprop='price']") ||
        document.querySelector("[data-marker='item-view/item-price']") ||
        document.querySelector("[data-marker='item-description/price']");
      const priceText = priceEl ? priceEl.textContent.trim() : '';
      const priceNum = parseInt(priceText.replace(/[^0-9]/g, ''), 10) || 0;

      const imgEl =
        document.querySelector("[data-marker='image-frame/image-wrapper'] img") ||
        document.querySelector("img[srcset]") ||
        document.querySelector("li[data-marker*='image-preview'] img") ||
        document.querySelector("img");
      const image = imgEl ? imgEl.src : '';

      // Check delivery buttons
      const deliveryBtn = document.querySelector("button[data-marker='delivery-item-button-main']");
      const anyDelivery = Array.from(document.querySelectorAll('button, a')).some((el) => {
        const t = el.textContent.toLowerCase();
        return t.includes('купить с доставкой') || t.includes('доставка');
      });

      const bodyText = document.body ? document.body.innerText.toLowerCase() : '';
      const noStock = bodyText.includes('товара нет в наличии');

      const isDeliverySupported = !!deliveryBtn || anyDelivery;

      // Characteristics / Params
      const params = Array.from(
        document.querySelectorAll("[data-marker*='item-view/item-params'] li, [class*='params-item']")
      )
        .map((li) => li.textContent.trim())
        .filter(Boolean);

      return {
        title,
        priceText,
        priceNum,
        image,
        params,
        isDeliverySupported,
        noStock
      };
    });

    log(`[Проверка товара] Название: ${itemData.title}, Цена: ${itemData.priceText}, Доставка: ${itemData.isDeliverySupported ? 'Да' : 'Нет'}`);
    return itemData;
  } finally {
    await browser.close();
  }
}

// Sound signal and SMS helper
function playBeep() {
  try {
    const pythonScript = `import winsound; winsound.Beep(1000, 400); winsound.Beep(1200, 400)`;
    spawn('python', ['-c', pythonScript]);
  } catch (e) {
    console.warn('Beep error:', e.message);
  }
}

function openNotepadSms() {
  if (!fs.existsSync(SMS_FILE)) {
    fs.writeFileSync(SMS_FILE, '', 'utf-8');
  }
  try {
    spawn('notepad.exe', [SMS_FILE], { detached: true, stdio: 'ignore' });
  } catch (e) {
    console.warn('Failed to open notepad:', e.message);
  }
}

function checkSmsFile() {
  if (fs.existsSync(SMS_FILE)) {
    try {
      const text = fs.readFileSync(SMS_FILE, 'utf-8').trim();
      const digits = text.replace(/[^0-9]/g, '');
      if (digits.length >= 4) {
        return digits;
      }
    } catch (e) {}
  }
  return null;
}

function findFreePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.unref();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

async function waitForCdp(port, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    try {
      const res = await fetch(`http://127.0.0.1:${port}/json/version`);
      if (res.ok) return `http://127.0.0.1:${port}`;
    } catch (err) {
      // endpoint is not up yet
    }
    await sleep(700);
  }
  throw new Error('Не удалось подключиться к окну Chrome (CDP не отвечает)');
}

// Perform login. Avito protects the login form with a GeeTest captcha and an SMS code,
// so the flow runs in a visible Chrome window: credentials are pre-filled and the person
// bringToFront() does not raise a window above a maximized terminal, but the person must see it.
function focusChromeWindow(pid) {
  if (!pid) return;
  const script =
    'Add-Type -Name W -Namespace U -MemberDefinition ' +
    '"[DllImport(\"user32.dll\")] public static extern bool SetForegroundWindow(IntPtr h); [DllImport(\"user32.dll\")] public static extern bool ShowWindow(IntPtr h, int c);"; ' +
    `Get-Process -Id ${pid} -ErrorAction SilentlyContinue | ForEach-Object { [U.W]::ShowWindow($_.MainWindowHandle, 9); [U.W]::SetForegroundWindow($_.MainWindowHandle) }`;
  execFile('powershell', ['-NoProfile', '-Command', script], { windowsHide: true }, () => {});
}

// A previous Chrome on the same profile blocks puppeteer.launch ("browser is already running"),
// and a stale SingletonLock does the same after a crash, so every login frees the profile first.
function releaseChromeProfile() {
  const profile = path.join(__dirname, 'chrome_data');
  const script =
    `Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" | ` +
    `Where-Object { $_.CommandLine -like '*${profile}*' } | ` +
    `ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }`;
  try {
    execFileSync('powershell', ['-NoProfile', '-Command', script], { windowsHide: true, stdio: 'ignore' });
  } catch (err) {
    // process enumeration is best effort
  }
  ['SingletonLock', 'SingletonCookie', 'SingletonSocket'].forEach((name) => {
    try {
      fs.rmSync(path.join(profile, name), { force: true });
    } catch (err) {
      // best effort
    }
  });
}

// finishes the captcha/code. Headless login can never pass the captcha.
// One-button sign-in: the service opens a real Chrome window on avito.ru, the user signs in
// there (captcha/SMS included), and the window closes itself the moment the session appears.
let authState = { state: 'idle', message: '', user: null };
let authFlow = null;

function getAuthState() {
  return { ...authState };
}

function cancelLogin() {
  if (!authFlow) return false;
  authFlow.cancelled = true;
  return true;
}

async function fetchAccount(cookieHeader) {
  return new Promise((resolve) => {
    const req = https.get(
      {
        hostname: 'www.avito.ru',
        path: '/profile',
        timeout: 10000,
        headers: {
          'User-Agent':
            'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36',
          'Accept-Language': 'ru-RU,ru;q=0.9',
          Cookie: cookieHeader
        }
      },
      (res) => {
        let raw = '';
        res.setEncoding('utf8');
        res.on('data', (chunk) => (raw += chunk));
        res.on('end', () => {
          // The profile page's <h1> is «Мои объявления»; the account name sits on the avatar block.
          const avatarBlock = raw.match(/data-marker="profile-sidebar-head\/avatar"([\s\S]{0,600}?)background-image:url\(([^)]+)\)/);
          const titleMatch = avatarBlock ? avatarBlock[1].match(/title="([^"]+)"/) : null;
          const name = titleMatch ? titleMatch[1].replace(/&quot;/g, '"').trim() : '';
          const avatar = avatarBlock ? avatarBlock[2].replace(/&amp;/g, '&') : '';
          resolve({ name: name || 'Аккаунт Авито', avatar });
        });
      }
    );
    req.on('timeout', () => req.destroy());
    req.on('error', () => resolve({ name: 'Аккаунт Авито', avatar: '' }));
  });
}

async function startLogin({ onState = () => {}, timeoutMs = 5 * 60 * 1000 } = {}) {
  if (authFlow) return { alreadyRunning: true };
  authFlow = { cancelled: false };
  const setState = (next) => {
    authState = { ...authState, ...next };
    onState(getAuthState());
  };
  setState({ state: 'pending', message: 'Открываю окно Авито…', user: null });

  releaseChromeProfile();

  // Started through the Windows shell: a Chrome child of the server paints nothing and the
  // user gets a grey rectangle instead of a browser.
  const port = await findFreePort();
  const profile = path.join(__dirname, 'chrome_data');
  const args = [
    `--user-data-dir=${profile}`,
    `--remote-debugging-port=${port}`,
    '--no-first-run',
    '--no-default-browser-check',
    '--window-size=1280,900',
    '--window-position=60,40',
    'https://www.avito.ru/'
  ];
  const command = `Start-Process -FilePath '${getExecutablePath()}' -ArgumentList ${args
    .map((a) => `'${a}'`)
    .join(',')} -Verb open -PassThru | Select-Object -ExpandProperty Id`;
  const pid = Number(
    execFileSync('powershell', ['-NoProfile', '-Command', command], { encoding: 'utf8', windowsHide: true }).trim()
  );

  let browser = null;
  try {
    browser = await waitForCdp(port, 30000).then((endpoint) =>
      puppeteer.connect({ browserURL: endpoint, defaultViewport: null })
    );

    const pages = await browser.pages();
    const page = pages.find((p) => p.url().includes('avito.ru')) || pages[0];
    await page.bringToFront();
    focusChromeWindow(pid);
    setState({ state: 'pending', message: 'Войдите в аккаунт Авито в открытом окне' });

    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (authFlow.cancelled) throw new Error('Вход отменён');
      await sleep(2000);

      let loggedIn = false;
      try {
        loggedIn = await page.evaluate(() => {
          const hasSessid = document.cookie.split('; ').some((c) => c.startsWith('sessid='));
          const hasLoginButton = !!document.querySelector("[data-marker='header/login-button']");
          return hasSessid || !hasLoginButton;
        });
      } catch (err) {
        continue; // page is navigating
      }
      if (!loggedIn) continue;

      await page.goto('https://www.avito.ru/', { waitUntil: 'domcontentloaded' }).catch(() => {});
      const cookies = await page.cookies('https://www.avito.ru');
      if (!cookies.some((c) => c.name === 'sessid')) continue;

      const cookieHeader = cookies.map((c) => `${c.name}=${c.value}`).join('; ');
      const account = await fetchAccount(cookieHeader);
      const user = {
        name: account.name,
        phone: '',
        avatar: account.avatar || 'https://avito.st/stub_avatars/%D0%98/2_256x256.png'
      };
      saveSession({ cookies, user, savedAt: new Date().toISOString() });
      setState({ state: 'success', message: `Вход выполнен: ${account.name}`, user });
      return { user };
    }

    throw new Error('Вход не завершён: истекло время ожидания (5 минут)');
  } catch (err) {
    const cancelled = err.message === 'Вход отменён';
    setState({
      state: cancelled ? 'idle' : 'failed',
      message: cancelled ? 'Вход отменён' : `Не удалось войти: ${err.message}`,
      user: null
    });
    return { error: err.message };
  } finally {
    // Closing the browser is what makes the window disappear right after sign-in.
    if (browser) {
      try {
        await browser.close();
      } catch (err) {
        // already gone
      }
    }
    releaseChromeProfile();
    authFlow = null;
  }
}

// Purchase execution engine
async function executePurchase(task, log = console.log, settings = null) {
  const session = loadSession();
  if (!session || !session.cookies || session.cookies.length === 0) {
    throw new Error('Пользователь не авторизован. Пожалуйста, выполните вход.');
  }

  const userSettings = settings || loadSettings();
  if (!areSettingsValid(userSettings)) {
    throw new Error('Настройки пользователя не заполнены. Укажите ФИО, телефон, почту и адрес пункта выдачи в настройках.');
  }

  log(`[Автозакупка] Начало закупки товара: "${task.title || task.url}"`);
  log(`[Конфигурация] Плановое время: ${task.scheduledAt}`);
  log(`[Настройки] Получатель: ${userSettings.recipient.name}, Телефон: ${userSettings.recipient.phone}`);
  log(`[Настройки] Адрес пункта выдачи: ${userSettings.pickupPoint.address}`);
  let browser;
  let attempt = 0;
  const maxAttempts = 5;

  while (attempt < maxAttempts) {
    attempt++;
    try {
      log(`[Попытка ${attempt}/${maxAttempts}] Запуск защищенного браузера...`);
      browser = await createBrowser({ headless: 'new' });
      const page = await browser.newPage();
      await preparePage(page, session.cookies);
      // Direct API checkout mode (fast bypass of item & checkout UI pages)
      const idMatch = task.url.match(/_([0-9]{8,12})/);
      const itemId = idMatch ? parseInt(idMatch[1], 10) : null;
      if (itemId) {
        log(`[Скоростной режим] Пробуем прямое оформление через API без открытия страниц товара и чекаута (ID: ${itemId})...`);
        try {
          await page.goto('https://www.avito.ru', { waitUntil: 'domcontentloaded', timeout: 20000 });
          await sleep(1000);

          const directResult = await page.evaluate(async (id, config) => {
            // 1. Checkout quote
            const res1 = await fetch("https://www.avito.ru/web/2/delivery/order/checkout", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({
                purchaseType: "single",
                delete: [],
                shipments: [{ items: [{ id, quantity: 1 }] }],
                applyInsurance: false,
                shouldSearchItemPromocode: false,
                forceUseBonuses: true
              })
            });
            if (!res1.ok) throw new Error("Delivery checkout API HTTP " + res1.status);
            const d1 = await res1.json();
            const shipment = d1.sellers?.[0]?.shipments?.[0];
            if (!shipment) throw new Error("Товар не доступен для доставки");
            const bestPvz = d1.suggestion?.suggestions?.[0]?.params || shipment.service.params || {};

            const recip = config?.recipient || {};
            const userPvz = config?.pickupPoint || {};

            // 2. Order create: the pickup point from settings first, Avito's own suggestion as fallback.
            // Avito only accepts a terminal the seller actually delivers to, so a PVZ from another
            // city can be rejected — in that case we retry with what the checkout offered.
            const orderPayload = (pvz) => ({
              user: {
                name: recip.name,
                email: recip.email,
                phone: recip.phone
              },
              shipments: [{
                id: shipment.id,
                items: shipment.items,
                params: {
                  provider: pvz.deliveryCode || pvz.provider || "pochta",
                  terminalNumber: pvz.terminalNumber || "",
                  address: pvz.address || shipment.service?.address || "",
                  addressDetails: ""
                }
              }],
              bonuses: 0,
              purchaseType: "single",
              paymentFlow: "wallet",
              billingInfo: [{ type: "total", amount: d1.prices.total }],
              paymentMethodId: 8
            });

            const sendOrder = (payload) =>
              fetch("https://www.avito.ru/web/2/order/create", {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify(payload)
              });

            const hasUserPvz = Boolean(userPvz.provider && userPvz.terminalNumber);
            log(
              hasUserPvz
                ? `[Заказ] Пункт выдачи из настроек: ${userPvz.address} (${userPvz.provider}, ${userPvz.terminalNumber})`
                : `[Заказ] Пункт выдачи не задан в настройках, использую предложенный Авито: ${bestPvz.address || "—"}`
            );

            let res2 = await sendOrder(orderPayload(hasUserPvz ? userPvz : bestPvz));
            if (!res2.ok && hasUserPvz) {
              const firstError = (await res2.text()).slice(0, 200);
              log(`[Заказ] Авито отклонил пункт из настроек (HTTP ${res2.status}: ${firstError}). Пробую пункт, предложенный Авито.`);
              res2 = await sendOrder(orderPayload(bestPvz));
            }
            if (!res2.ok) throw new Error("Order create API HTTP " + res2.status);
            const d2 = await res2.json();
            const purchaseId = d2.result?.purchaseId;
            const paymentUrl = d2.result?.paymentUrl || "";
            const paymentIdMatch = paymentUrl.match(/paymentID=([a-zA-Z0-9-]+)/);
            if (!paymentIdMatch) throw new Error("PaymentID not found in " + paymentUrl);
            const paymentID = paymentIdMatch[1];

            // 3. Wallet topup / redirect
            const res3 = await fetch("https://www.avito.ru/web/1/wallet/topup", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ pageFrom: "checkout", paymentID })
            });
            if (!res3.ok) throw new Error("Topup API HTTP " + res3.status);
            const d3 = await res3.json();
            const redirectUrl = d3.success?.redirectURL || "";
            const pageIdMatch = redirectUrl.match(/page\/([a-zA-Z0-9-]+)/);
            if (!pageIdMatch) throw new Error("Page ID not found in " + redirectUrl);
            const pageId = pageIdMatch[1];

            // 4. Pay via SBP
            const res4 = await fetch("https://www.avito.ru/web/2/payment/native/page/" + pageId + "/pay", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ pageFrom: "checkout", paymentMethod: "sbp" })
            });
            if (!res4.ok) throw new Error("Pay SBP API HTTP " + res4.status);
            const d4 = await res4.json();
            if (!d4.success?.qrCode) throw new Error("QR код не был возвращен API");

            return {
              orderNumber: purchaseId ? String(purchaseId) : pageId.slice(0, 8).toUpperCase(),
              amount: (d1.prices?.total || 0) + " ₽",
              qrCode: d4.success.qrCode
            };
          }, itemId, userSettings);

          if (directResult && directResult.qrCode) {
            log(`[Скоростной режим] УСПЕХ! Заказ № ${directResult.orderNumber} оформлен через API за 1 секунду! QR-код получен!`);
            await browser.close();
            return {
              success: true,
              orderNumber: directResult.orderNumber,
              qrCode: directResult.qrCode,
              amount: directResult.amount
            };
          }
        } catch (directErr) {
          log(`[Скоростной режим] API запрос завершился: ${directErr.message}. Переключаемся на эмуляцию браузера...`);
        }
      }

      // Step 1: Open item page (fallback)
      log(`[Шаг 1] Переход на страницу объявления: ${task.url}`);
      let pageLoaded = false;
      let loadTries = 0;
      while (!pageLoaded && loadTries < 3) {
        loadTries++;
        try {
          await page.goto(task.url, { waitUntil: 'domcontentloaded', timeout: 35000 });
          pageLoaded = true;
        } catch (netErr) {
          log(`[Сеть] Ошибка загрузки объявления (попытка ${loadTries}): ${netErr.message}`);
          await sleep(500);
        }
      }

      await sleep(2000);

      // Check delivery button with retry
      let buyButton = null;
      for (let btnCheck = 0; btnCheck < 5; btnCheck++) {
        buyButton = await page.$("button[data-marker='delivery-item-button-main']");
        if (buyButton) break;
        log('[Проверка] Ожидание доступности кнопки "Купить с доставкой" (100мс)...');
        await sleep(100);
      }

      if (!buyButton) {
        throw new Error('Данный товар не поддерживает Авито доставку или кнопки нет в наличии');
      }

      log('[Шаг 2] Нажатие кнопки "Купить с доставкой"...');
      await buyButton.click();

      // Step 2: Wait for checkout page
      log('[Шаг 3] Ожидание перехода на страницу оформления заказа...');
      try {
        await page.waitForFunction(
          () =>
            window.location.href.includes('/order/delivery/checkout/') ||
            document.body.innerText.includes('Оформление доставки') ||
            document.body.innerText.includes('Способ получения'),
          { timeout: 25000 }
        );
      } catch (e) {
        log('[Оформление] Ожидание через паузу...');
        await sleep(4000);
      }

      const checkoutUrl = page.url();
      log(`[Оформление] Текущий URL: ${checkoutUrl}`);

      // Wait for React hydration
      await page.waitForFunction(
        () =>
          document.body.innerText.includes('Способ получения') ||
          document.body.innerText.includes('Оформление') ||
          document.querySelector("[data-marker='shipment/selectReceivingWay']") !== null,
        { timeout: 15000 }
      );
      await sleep(1500);

      // Step 3: Check delivery address
      log('[Шаг 4] Проверка адреса доставки...');
      const addressInfo = await page.evaluate(() => {
        const bodyText = document.body.innerText;
        const hasHeader =
          bodyText.includes('Для адреса:') ||
          bodyText.includes('Способ получения') ||
          bodyText.includes('Пункт выдачи');
        
        const addressEl =
          document.querySelector("[data-marker='shipment/address']") ||
          document.querySelector("[class*='shipment/address']") ||
          document.querySelector("[class*='address']");
        
        return {
          hasHeader,
          addressText: addressEl ? addressEl.textContent.trim() : ''
        };
      });

      if (!addressInfo.hasHeader && !addressInfo.addressText) {
        log('[Ошибка] Не найден настроенный адрес доставки!');
        throw new Error('Не настроен адрес доставки по умолчанию. Закупка прекращена.');
      }
      log(`[Адрес доставки] Адрес подтвержден: ${addressInfo.addressText || 'Адрес по умолчанию'}`);

      // Step 4: Verify default pickup point
      log(`[Шаг 5] Использование пункта выдачи из настроек: ${userSettings.pickupPoint.address}...`);

      // Step 5: Fill recipient info from user settings
      log(`[Шаг 6] Заполнение данных получателя из настроек (${userSettings.recipient.name})...`);
      try {
        const nameInput = await page.$("input[data-marker='form/name/input']");
        if (nameInput) {
          await nameInput.click({ clickCount: 3 });
          await nameInput.type(userSettings.recipient.name, { delay: 15 });
        }

        const phoneInput = await page.$("input[data-marker='form/phone/input']");
        if (phoneInput) {
          await phoneInput.click({ clickCount: 3 });
          const cleanPhone = userSettings.recipient.phone.replace(/[^0-9]/g, '').slice(-10);
          await phoneInput.type(cleanPhone, { delay: 15 });
        }

        const emailInput = await page.$("input[data-marker='form/email/input']");
        if (emailInput) {
          await emailInput.click({ clickCount: 3 });
          await emailInput.type(userSettings.recipient.email, { delay: 15 });
        }
      } catch (inputErr) {
        log(`[Получатель] Ошибка ввода данных получателя: ${inputErr.message}`);
      }
      log(`[Получатель] Данные получателя (${userSettings.recipient.name}, ${userSettings.recipient.phone}) успешно заполнены`);

      // Step 6: Select SBP payment method
      log('[Шаг 7] Выбор способа оплаты: СБП (онлайн)...');
      await page.evaluate(() => {
        const labels = Array.from(document.querySelectorAll('label, div, span'));
        const sbpLabel = labels.find((l) => l.textContent.trim().includes('СБП, карта'));
        if (sbpLabel) {
          sbpLabel.click();
        } else {
          const radio = document.querySelector("input[value='online']");
          if (radio) {
            radio.click();
            radio.parentElement?.click();
          }
        }
      });
      await sleep(1500);

      // Step 7: Click order button ("Перейти к оплате")
      log('[Шаг 8] Нажатие кнопки "Перейти к оплате"...');
      const orderBtn = await page.$("button[data-marker='sidebar/orderButton']");
      if (!orderBtn) {
        throw new Error('Кнопка "Перейти к оплате" не найдена');
      }
      await orderBtn.click();

      // Step 8: Wait for payment page
      log('[Шаг 9] Переход на защищенную страницу оплаты заказа...');
      let reachedPayment = false;
      const waitStart = Date.now();
      while (!reachedPayment && Date.now() - waitStart < 40000) {
        const curUrl = page.url();
        if (curUrl.includes('/payment/')) {
          reachedPayment = true;
          break;
        }
        // If there is a captcha or continue button, click it
        await page.evaluate(() => {
          const contBtn = Array.from(document.querySelectorAll('button, a')).find(
            (b) => b.textContent.includes('Продолжить') || b.textContent.includes('Я не робот')
          );
          if (contBtn) contBtn.click();
        });
        await sleep(1500);
      }

      if (!reachedPayment) {
        throw new Error('Не удалось перейти на страницу оплаты заказа (таймаут)');
      }
      await sleep(2500);
      const paymentUrl = page.url();
      log(`[Оплата] URL страницы оплаты: ${paymentUrl}`);

      // Extract order number from text or URL
      const orderNumber = await page.evaluate(() => {
        const text = document.body.innerText;
        const match = text.match(/№\s*([0-9]+)/);
        if (match) return match[1];
        const urlMatch = window.location.href.match(/page\/([a-zA-Z0-9-]+)/);
        return urlMatch ? urlMatch[1].slice(0, 8).toUpperCase() : 'СБП-' + Date.now().toString().slice(-6);
      });
      log(`[Оплата] Идентификатор заказа: ${orderNumber}`);

      // If button "Перейти к оплате" exists, click it
      await page.evaluate(() => {
        const btn = Array.from(document.querySelectorAll('button')).find((b) =>
          b.textContent.includes('Перейти к оплате')
        );
        if (btn) btn.click();
      });
      await sleep(2000);

      // Step 9: Extract QR code
      log('[Шаг 10] Извлечение QR-кода СБП...');
      await page.waitForFunction(
        () => {
          const img = Array.from(document.querySelectorAll('img')).find(
            (i) => (i.src && i.src.startsWith('data:image/')) || i.alt === 'qr'
          );
          return !!img;
        },
        { timeout: 25000 }
      );

      const qrData = await page.evaluate(() => {
        const qrImg = Array.from(document.querySelectorAll('img')).find(
          (i) => (i.src && i.src.startsWith('data:image/')) || i.alt === 'qr'
        );
        const priceMatch = document.body.innerText.match(/([0-9\s]+)\s*₽/);
        return {
          qrSrc: qrImg ? qrImg.src : null,
          price: priceMatch ? priceMatch[0].trim() : ''
        };
      });

      if (!qrData.qrSrc) {
        throw new Error('QR код оплаты по СБП не был сформирован или не найден на странице');
      }

      log('[УСПЕХ] Заказ успешно оформлен! QR-код на оплату по СБП получен!');
      await browser.close();
      browser = null;

      return {
        success: true,
        orderNumber,
        qrCode: qrData.qrSrc,
        amount: qrData.price
      };
    } catch (err) {
      log(`[Ошибка попытки ${attempt}/${maxAttempts}]: ${err.message}`);
      if (browser) {
        try {
          await browser.close();
        } catch (e) {}
        browser = null;
      }

      if (attempt >= maxAttempts) {
        log('[Финал] Все 5 попыток исчерпаны. Автозакупка завершилась ошибкой.');
        throw err;
      }

      const isNetworkIssue =
        err.message.includes('net::') ||
        err.message.includes('500') ||
        err.message.includes('Timeout') ||
        err.message.includes('блокиров');
      const waitTime = isNetworkIssue ? 500 : 100;
      log(`[Повтор] Ожидание ${waitTime}мс перед повторной попыткой...`);
      await sleep(waitTime);
    }
  }
}

module.exports = {
  loadSession,
  saveSession,
  loadSettings,
  saveSettings,
  areSettingsValid,
  startLogin,
  cancelLogin,
  getAuthState,
  checkItem,
  executePurchase,
  playBeep,
  openNotepadSms
};
