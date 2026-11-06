const express = require('express');
const cors = require('cors');
const http = require('http');
const WebSocket = require('ws');
const fs = require('fs');
const path = require('path');
const {
  loadSession,
  saveSession,
  loadSettings,
  saveSettings,
  areSettingsValid,
  startLogin,
  cancelLogin,
  getAuthState,
  checkItem,
  executePurchase
} = require('./engine');
const pvzService = require('./pvzService');
const dostavkaPvz = require('./dostavkaPvzService');
const PORT = process.env.PORT || 3001;
const TASKS_FILE = path.join(__dirname, 'tasks.json');

// Avito marks a real login with the `sessid` cookie; without it the jar is a stale shell
// and every API call answers 401, so a session must never be reported as valid on cookies alone.
function sessionHasLoginCookie(session) {
  return Boolean(session && Array.isArray(session.cookies) && session.cookies.some((c) => c.name === 'sessid'));
}

const app = express();
app.use(cors());
app.use(express.json());

// Serve static frontend build if present
const distPath = path.join(__dirname, 'frontend', 'dist');
if (fs.existsSync(distPath)) {
  app.use(express.static(distPath));
}

const server = http.createServer(app);
const wss = new WebSocket.Server({ server, path: '/ws' });

// WebSocket broadcasting
function broadcast(type, payload) {
  const message = JSON.stringify({ type, payload });
  wss.clients.forEach((client) => {
    if (client.readyState === WebSocket.OPEN) {
      client.send(message);
    }
  });
}

wss.on('connection', (ws) => {
  console.log('[WS] Client connected');
  ws.send(JSON.stringify({ type: 'INIT', payload: { tasks: loadTasks(), session: loadSession(), settings: loadSettings() } }));
});

// Task storage
function loadTasks() {
  if (fs.existsSync(TASKS_FILE)) {
    try {
      return JSON.parse(fs.readFileSync(TASKS_FILE, 'utf-8'));
    } catch (e) {
      console.error('Error loading tasks:', e.message);
    }
  }
  return [];
}

function saveTasks(tasks) {
  fs.writeFileSync(TASKS_FILE, JSON.stringify(tasks, null, 2), 'utf-8');
}

let tasks = loadTasks();

// Append log to task and broadcast
function appendTaskLog(taskId, message) {
  const timestamp = new Date().toLocaleTimeString('ru-RU');
  const logEntry = `[${timestamp}] ${message}`;
  console.log(`[Task ${taskId}] ${logEntry}`);
  
  const task = tasks.find((t) => t.id === taskId);
  if (task) {
    if (!task.logs) task.logs = [];
    task.logs.push(logEntry);
    saveTasks(tasks);
    broadcast('TASK_LOG', { taskId, log: logEntry });
  }
}

// REST APIs
app.get('/api/status', (req, res) => {
  const session = loadSession();
  res.json({
    authenticated: sessionHasLoginCookie(session),
    user: session ? session.user : null,
    auth: getAuthState()
  });
});

app.get('/api/settings', (req, res) => {
  const settings = loadSettings();
  res.json({
    settings,
    isValid: areSettingsValid(settings)
  });
});

app.post('/api/settings', (req, res) => {
  const { recipient, pickupPoint } = req.body;
  if (
    !recipient ||
    !recipient.name ||
    !recipient.phone ||
    !recipient.email ||
    !pickupPoint ||
    !pickupPoint.address
  ) {
    return res.status(400).json({
      error: 'Заполните все обязательные поля (ФИО, телефон, почту и адрес пункта выдачи)'
    });
  }

  const updatedSettings = {
    recipient: {
      name: recipient.name.trim(),
      phone: recipient.phone.trim(),
      email: recipient.email.trim()
    },
    pickupPoint: {
      address: pickupPoint.address.trim(),
      provider: pickupPoint.provider ? pickupPoint.provider.trim() : 'pochta',
      terminalNumber: pickupPoint.terminalNumber ? pickupPoint.terminalNumber.trim() : ''
    }
  };

  saveSettings(updatedSettings);
  broadcast('SETTINGS_UPDATED', { settings: updatedSettings });
  res.json({ success: true, settings: updatedSettings, isValid: true });
});

app.get('/api/pvz-points', async (req, res) => {
  const lat = parseFloat(req.query.lat) || 55.578;
  const lon = parseFloat(req.query.lon) || 42.046;
  const spanLat = parseFloat(req.query.spanLat) || 0.04;
  const spanLon = parseFloat(req.query.spanLon) || 0.06;

  // Pickup points come from Avito's public delivery site (dostavka.avito.com):
  // the same terminal registry as the checkout map, but without a login requirement.
  try {
    const result = await dostavkaPvz.fetchPoints({ centerLat: lat, centerLon: lon, spanLat, spanLon });
    return res.json({ points: result.points, total: result.total, source: 'avito-delivery' });
  } catch (err) {
    return res.json({
      points: [],
      source: 'error',
      message: `Не удалось загрузить пункты выдачи Авито: ${err.message}`
    });
  }
});

app.get('/api/pvz-info', async (req, res) => {
  const ids = String(req.query.ids || '')
    .split(',')
    .map((id) => id.trim())
    .filter(Boolean);
  if (ids.length === 0) {
    return res.json({ info: {} });
  }

  try {
    const info = await dostavkaPvz.fetchInfos(ids);
    return res.json({ info });
  } catch (err) {
    return res.status(502).json({ info: {}, error: `Не удалось загрузить адреса пунктов выдачи: ${err.message}` });
  }
});

app.get('/api/geocode', async (req, res) => {
  const { q } = req.query;
  const results = await pvzService.geocode(q);
  res.json({ results });
});

app.get('/api/reverse-geocode', async (req, res) => {
  const lat = parseFloat(req.query.lat);
  const lon = parseFloat(req.query.lon);
  if (isNaN(lat) || isNaN(lon)) {
    return res.status(400).json({ error: 'Координаты не указаны' });
  }
  const address = await pvzService.reverseGeocode(lat, lon);
  res.json({ address });
});

app.post('/api/auth/start', (req, res) => {
  if (getAuthState().state === 'pending') {
    return res.status(409).json({ error: 'Вход уже выполняется в открытом окне Авито' });
  }
  res.json({ started: true });
  startLogin({ onState: (state) => broadcast('AUTH_STATE', state) }).catch((err) => {
    broadcast('AUTH_STATE', { state: 'failed', message: err.message, user: null });
  });
});

app.post('/api/auth/cancel', (req, res) => {
  const cancelled = cancelLogin();
  res.json({ cancelled });
});

app.post('/api/logout', (req, res) => {
  const sessionFile = path.join(__dirname, 'avito_session.json');
  if (fs.existsSync(sessionFile)) {
    fs.unlinkSync(sessionFile);
  }
  broadcast('LOGOUT', {});
  res.json({ success: true });
});

app.post('/api/check-item', async (req, res) => {
  res.json({ success: true, item: itemData });
});

app.get('/api/tasks', (req, res) => {
  res.json({ tasks });
});

app.post('/api/tasks', async (req, res) => {
  const { url, scheduledAt, itemInfo } = req.body;
  if (!url || !scheduledAt) {
    return res.status(400).json({ error: 'Укажите ссылку на товар и время закупки' });
  }

  const settings = loadSettings();
  if (!areSettingsValid(settings)) {
    return res.status(400).json({
      error: 'Для планирования покупки необходимо заполнить настройки пользователя (ФИО, телефон, почту и адрес пункта выдачи)'
    });
  }
  const newTask = {
    id: 'task_' + Date.now(),
    url,
    title: itemInfo?.title || 'Товар Авито',
    priceText: itemInfo?.priceText || '',
    priceNum: itemInfo?.priceNum || 0,
    image: itemInfo?.image || '',
    params: itemInfo?.params || [],
    scheduledAt, // ISO string or timestamp
    status: 'pending', // pending | running | awaiting_payment | error
    errorMessage: null,
    orderNumber: null,
    qrCode: null,
    logs: [`[${new Date().toLocaleTimeString('ru-RU')}] Покупка запланирована на ${new Date(scheduledAt).toLocaleString('ru-RU')}`],
    createdAt: new Date().toISOString()
  };

  tasks.unshift(newTask);
  saveTasks(tasks);
  broadcast('TASK_ADDED', { task: newTask });
  res.json({ success: true, task: newTask });
});

app.put('/api/tasks/:id', (req, res) => {
  const { id } = req.params;
  const { scheduledAt, url } = req.body;
  const task = tasks.find((t) => t.id === id);
  if (!task) {
    return res.status(404).json({ error: 'Задача не найдена' });
  }

  if (scheduledAt) task.scheduledAt = scheduledAt;
  if (url) task.url = url;
  if (task.status === 'error') {
    task.status = 'pending';
    task.errorMessage = null;
  }
  task.logs.push(`[${new Date().toLocaleTimeString('ru-RU')}] Задача отредактирована`);

  saveTasks(tasks);
  broadcast('TASK_UPDATED', { task });
  res.json({ success: true, task });
});

app.delete('/api/tasks/:id', (req, res) => {
  const { id } = req.params;
  const index = tasks.findIndex((t) => t.id === id);
  if (index === -1) {
    return res.status(404).json({ error: 'Задача не найдена' });
  }

  const deleted = tasks.splice(index, 1)[0];
  saveTasks(tasks);
  broadcast('TASK_DELETED', { taskId: id });
  res.json({ success: true, taskId: id });
});

// Immediate run
app.post('/api/tasks/:id/run', async (req, res) => {
  const { id } = req.params;
  const task = tasks.find((t) => t.id === id);
  if (!task) {
    return res.status(404).json({ error: 'Задача не найдена' });
  }

  res.json({ success: true, message: 'Запуск автозакупки инициирован' });
  runTask(task);
});

async function runTask(task) {
  if (task.status === 'running') return;

  if (!sessionHasLoginCookie(loadSession())) {
    task.status = 'error';
    task.errorMessage = 'Сессия Авито истекла. Войдите в аккаунт заново.';
    appendTaskLog(task.id, `ОШИБКА: ${task.errorMessage}`);
    saveTasks(tasks);
    broadcast('TASK_UPDATED', { task });
    return;
  }

  task.status = 'running';
  task.errorMessage = null;
  saveTasks(tasks);
  broadcast('TASK_UPDATED', { task });

  try {
    const settings = loadSettings();
    const result = await executePurchase(task, (logMsg) => {
      appendTaskLog(task.id, logMsg);
    }, settings);
    task.status = 'awaiting_payment';
    task.qrCode = result.qrCode;
    task.orderNumber = result.orderNumber;
    if (result.amount) task.paymentAmount = result.amount;
    appendTaskLog(task.id, `Закупка выполнена! Номер заказа: ${result.orderNumber}. Ожидает оплаты.`);
  } catch (err) {
    task.status = 'error';
    task.errorMessage = err.message;
    appendTaskLog(task.id, `ОШИБКА: ${err.message}`);
  } finally {
    saveTasks(tasks);
    broadcast('TASK_UPDATED', { task });
  }
}

// Background scheduler
setInterval(() => {
  const now = Date.now();
  for (const task of tasks) {
    if (task.status === 'pending') {
      const scheduleTime = new Date(task.scheduledAt).getTime();
      if (now >= scheduleTime) {
        console.log(`[Scheduler] Triggering task ${task.id} scheduled for ${task.scheduledAt}`);
        runTask(task);
      }
    }
  }
}, 1000);

// Default route for SPA
app.use((req, res) => {
  const indexPath = path.join(distPath, 'index.html');
  if (fs.existsSync(indexPath)) {
    res.sendFile(indexPath);
  } else {
    res.send('AvitoAutoBuy backend is running. Frontend dev server is on port 3000.');
  }
});

server.listen(PORT, () => {
  console.log(`[Server] AvitoAutoBuy server listening on port ${PORT}`);
});
