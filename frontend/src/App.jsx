import React, { useState, useEffect, useRef } from 'react';
import {
  Calendar,
  Clock,
  CheckCircle2,
  AlertCircle,
  Play,
  Trash2,
  Edit2,
  ChevronDown,
  ChevronUp,
  ExternalLink,
  QrCode,
  LogOut,
  User,
  Plus,
  RefreshCw,
  X,
  ShieldAlert,
  ShoppingBag,
  CreditCard,
  Zap,
  Tag,
  Settings,
  MapPin,
  UserCheck,
  Mail,
  Phone,
  AlertTriangle,
  Check
} from 'lucide-react';
import PvzYandexMapModal from './PvzYandexMapModal';
import { providerName } from './providers';

export default function App() {
  const [tasks, setTasks] = useState([]);
  const [session, setSession] = useState(null);
  const [settings, setSettings] = useState({
    recipient: { name: '', phone: '', email: '' },
    pickupPoint: { address: '', provider: 'pochta', terminalNumber: '' }
  });
  const [settingsValid, setSettingsValid] = useState(false);
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [settingsSaveMsg, setSettingsSaveMsg] = useState('');
  const [showPvzMapModal, setShowPvzMapModal] = useState(false);

  const [showUserMenu, setShowUserMenu] = useState(false);
  const [showScheduleModal, setShowScheduleModal] = useState(false);
  const [showLoginModal, setShowLoginModal] = useState(false);
  const [editingTask, setEditingTask] = useState(null);
  const [expandedTasks, setExpandedTasks] = useState(new Set());

  // Form states for schedule modal
  const [itemUrl, setItemUrl] = useState('');
  const [scheduledAt, setScheduledAt] = useState('');
  const [checkingUrl, setCheckingUrl] = useState(false);
  const [checkedItem, setCheckedItem] = useState(null);
  const [itemCheckError, setItemCheckError] = useState('');
  const [scheduleLoading, setScheduleLoading] = useState(false);

  // One-button Avito sign-in: the backend opens a real browser window and closes it on success
  const [authState, setAuthState] = useState('idle');
  const [authMessage, setAuthMessage] = useState('');
  const [authLoading, setAuthLoading] = useState(false);

  const wsRef = useRef(null);

  // Initialize data and WebSocket
  useEffect(() => {
    fetchStatus();
    fetchTasks();
    fetchSettings();
    setupWebSocket();

    return () => {
      if (wsRef.current) wsRef.current.close();
    };
  }, []);

  function setupWebSocket() {
    const protocol = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const wsUrl = `${protocol}//${window.location.host}/ws`;
    const ws = new WebSocket(wsUrl);
    wsRef.current = ws;

    ws.onmessage = (event) => {
      try {
        const { type, payload } = JSON.parse(event.data);
        if (type === 'INIT') {
          if (payload.tasks) setTasks(payload.tasks);
          if (payload.session) setSession(payload.session);
          if (payload.settings) {
            setSettings(payload.settings);
            validateSettings(payload.settings);
          }
        } else if (type === 'TASK_ADDED') {
          setTasks((prev) => [payload.task, ...prev.filter((t) => t.id !== payload.task.id)]);
        } else if (type === 'TASK_UPDATED') {
          setTasks((prev) => prev.map((t) => (t.id === payload.task.id ? payload.task : t)));
        } else if (type === 'TASK_DELETED') {
          setTasks((prev) => prev.filter((t) => t.id !== payload.taskId));
        } else if (type === 'TASK_LOG') {
          setTasks((prev) =>
            prev.map((t) => {
              if (t.id === payload.taskId) {
                const logs = t.logs ? [...t.logs, payload.log] : [payload.log];
                return { ...t, logs };
              }
              return t;
            })
          );
        } else if (type === 'SETTINGS_UPDATED') {
          if (payload.settings) {
            setSettings(payload.settings);
            validateSettings(payload.settings);
          }
        } else if (type === 'AUTH_STATE') {
          setAuthState(payload.state || 'idle');
          setAuthMessage(payload.message || '');
          if (payload.state === 'success') {
            setSession({ user: payload.user });
            setShowLoginModal(false);
          }
        } else if (type === 'LOGOUT') {
          setSession(null);
        }
      } catch (err) {
        console.error('WS parse error:', err);
      }
    };

    ws.onclose = () => {
      setTimeout(setupWebSocket, 3000);
    };
  }

  function validateSettings(s) {
    const isValid = !!(
      s &&
      s.recipient?.name?.trim() &&
      s.recipient?.phone?.trim() &&
      s.recipient?.email?.trim() &&
      s.pickupPoint?.address?.trim()
    );
    setSettingsValid(isValid);
    return isValid;
  }

  async function fetchStatus() {
    try {
      const res = await fetch('/api/status');
      const data = await res.json();
      if (data.authenticated) {
        setSession({ user: data.user });
      } else {
        setSession(null);
      }
      if (data.auth) {
        setAuthState(data.auth.state || 'idle');
        setAuthMessage(data.auth.message || '');
      }
    } catch (e) {
      console.error('Error fetching status:', e);
    }
  }

  async function fetchTasks() {
    try {
      const res = await fetch('/api/tasks');
      const data = await res.json();
      if (data.tasks) {
        setTasks(data.tasks);
      }
    } catch (e) {
      console.error('Error fetching tasks:', e);
    }
  }

  async function fetchSettings() {
    try {
      const res = await fetch('/api/settings');
      const data = await res.json();
      if (data.settings) {
        setSettings(data.settings);
        setSettingsValid(data.isValid);
      }
    } catch (e) {
      console.error('Error fetching settings:', e);
    }
  }

  async function handleSaveSettings(e) {
    e.preventDefault();
    setSavingSettings(true);
    setSettingsSaveMsg('');
    try {
      const res = await fetch('/api/settings', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(settings)
      });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || 'Ошибка при сохранении настроек');
      }
      setSettings(data.settings);
      setSettingsValid(data.isValid);
      setSettingsSaveMsg('Настройки успешно сохранены!');
      setTimeout(() => {
        setShowSettingsModal(false);
        setSettingsSaveMsg('');
      }, 1000);
    } catch (err) {
      alert(err.message);
    } finally {
      setSavingSettings(false);
    }
  }

  async function handleAuthStart() {
    setAuthLoading(true);
    setAuthMessage('');
    try {
      const res = await fetch('/api/auth/start', { method: 'POST' });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || 'Не удалось открыть окно входа');
      }
      setAuthState('pending');
      setAuthMessage('Окно Авито открыто. Войдите в аккаунт — оно закроется само.');
    } catch (err) {
      setAuthState('failed');
      setAuthMessage(err.message);
    } finally {
      setAuthLoading(false);
    }
  }

  async function handleAuthCancel() {
    try {
      await fetch('/api/auth/cancel', { method: 'POST' });
    } catch (err) {
      console.error('Auth cancel error:', err);
    }
    setAuthState('idle');
    setAuthMessage('');
  }

  async function handleLogout() {
    try {
      await fetch('/api/logout', { method: 'POST' });
      setSession(null);
      setShowUserMenu(false);
    } catch (e) {
      console.error('Logout error:', e);
    }
  }

  // Check item link
  async function handleCheckItem(urlToCheck) {
    const url = urlToCheck || itemUrl;
    if (!url || !url.includes('avito.ru')) {
      setItemCheckError('Пожалуйста, введите корректную ссылку на объявление Авито');
      setCheckedItem(null);
      return;
    }

    setCheckingUrl(true);
    setItemCheckError('');
    setCheckedItem(null);

    try {
      const res = await fetch('/api/check-item', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ url })
      });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || 'Не удалось проверить товар');
      }

      if (!data.item || !data.item.isDeliverySupported) {
        setItemCheckError('Данный товар не поддерживает Авито доставку');
        setCheckedItem(null);
      } else {
        setCheckedItem(data.item);
      }
    } catch (err) {
      setItemCheckError(err.message);
    } finally {
      setCheckingUrl(false);
    }
  }

  // Schedule task
  async function handleScheduleSubmit(e) {
    e.preventDefault();
    if (!settingsValid) {
      alert('Перед планированием закупки необходимо заполнить настройки пользователя (получатель и пункт выдачи)!');
      setShowSettingsModal(true);
      return;
    }

    if (!itemUrl || !scheduledAt) {
      alert('Заполните ссылку на товар и время закупки');
      return;
    }

    setScheduleLoading(true);
    try {
      let currentItemInfo = checkedItem;
      if (!currentItemInfo) {
        const checkRes = await fetch('/api/check-item', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ url: itemUrl })
        });
        const checkData = await checkRes.json();
        if (!checkData.item?.isDeliverySupported) {
          setItemCheckError('Данный товар не поддерживает Авито доставку');
          setScheduleLoading(false);
          return;
        }
        currentItemInfo = checkData.item;
      }

      const res = await fetch('/api/tasks', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          url: itemUrl,
          scheduledAt,
          itemInfo: currentItemInfo
        })
      });
      const data = await res.json();
      if (!res.ok || data.error) {
        throw new Error(data.error || 'Ошибка при создании задачи');
      }

      setShowScheduleModal(false);
      setItemUrl('');
      setScheduledAt('');
      setCheckedItem(null);
      setItemCheckError('');
    } catch (err) {
      alert(err.message);
    } finally {
      setScheduleLoading(false);
    }
  }

  // Edit task
  async function handleEditSubmit(e) {
    e.preventDefault();
    if (!editingTask) return;

    try {
      const res = await fetch(`/api/tasks/${editingTask.id}`, {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          scheduledAt: editingTask.scheduledAt,
          url: editingTask.url
        })
      });
      if (res.ok) {
        setEditingTask(null);
      }
    } catch (err) {
      alert(err.message);
    }
  }

  // Delete task
  async function handleDeleteTask(taskId) {
    if (!window.confirm('Вы действительно хотите удалить эту запланированную покупку?')) {
      return;
    }
    try {
      await fetch(`/api/tasks/${taskId}`, { method: 'DELETE' });
    } catch (err) {
      alert(err.message);
    }
  }

  // Run task immediately
  async function handleRunTask(taskId) {
    try {
      await fetch(`/api/tasks/${taskId}/run`, { method: 'POST' });
    } catch (err) {
      alert(err.message);
    }
  }

  // Toggle card expansion
  function toggleExpand(taskId) {
    setExpandedTasks((prev) => {
      const next = new Set(prev);
      if (next.has(taskId)) {
        next.delete(taskId);
      } else {
        next.add(taskId);
      }
      return next;
    });
  }

  // Open schedule dialog
  function openScheduleDialog() {
    const nextTime = new Date(Date.now() + 5 * 60 * 1000);
    const tzOffset = nextTime.getTimezoneOffset() * 60000;
    const localISOTime = new Date(nextTime.getTime() - tzOffset).toISOString().slice(0, 16);
    setScheduledAt(localISOTime);
    setItemUrl('');
    setCheckedItem(null);
    setItemCheckError('');
    setShowScheduleModal(true);
  }

  return (
    <div className="app-container">
      {/* Header */}
      <header className="app-header">
        <a href="#" className="brand">
          <div className="brand-logo">A</div>
          <div className="brand-text">
            Avito<span>AutoBuy</span>
          </div>
        </a>

        <div className="header-center">
          <button className="btn-schedule-main" onClick={openScheduleDialog}>
            <Plus size={18} />
            Запланировать покупку
          </button>
        </div>

        <div className="header-right">
          {/* Settings Button */}
          <button
            className="btn-settings-header"
            onClick={() => setShowSettingsModal(true)}
            title="Настройки получателя и пункта выдачи"
          >
            <Settings size={16} />
            <span>Настройки</span>
            <span className={`settings-badge ${settingsValid ? 'valid' : 'invalid'}`}>
              {settingsValid ? '✓ Заполнено' : '⚠️ Требуется'}
            </span>
          </button>

          {/* User Profile */}
          {session && session.user ? (
            <div style={{ position: 'relative' }}>
              <button
                className="user-profile-btn"
                onClick={() => setShowUserMenu(!showUserMenu)}
              >
                <img
                  src={session.user.avatar || 'https://avito.st/stub_avatars/%D0%98/2_256x256.png'}
                  alt="User"
                  className="user-avatar"
                />
                <span>{session.user.name || 'Иван'}</span>
              </button>

              {showUserMenu && (
                <div className="user-dropdown">
                  <div style={{ padding: '8px 12px', fontSize: '12px', color: 'var(--text-muted)' }}>
                    {session.user.phone}
                  </div>
                  <hr style={{ borderColor: 'var(--border-color)', margin: '4px 0' }} />
                  <button
                    className="user-dropdown-item"
                    onClick={() => {
                      setShowUserMenu(false);
                      setShowSettingsModal(true);
                    }}
                  >
                    <Settings size={16} />
                    Настройки пользователя
                  </button>
                  <button className="user-dropdown-item logout" onClick={handleLogout}>
                    <LogOut size={16} />
                    Выйти
                  </button>
                </div>
              )}
            </div>
          ) : (
            <button
              className="btn-secondary"
              onClick={() => {
                setAuthState('idle');
                setAuthMessage('');
                setShowLoginModal(true);
              }}
            >
              <User size={16} />
              Войти в Авито
            </button>
          )}
        </div>
      </header>

      {/* Main Content */}
      <main className="main-content">
        <div className="page-title-row">
          <div>
            <h1 className="page-title">Запланированные покупки</h1>
            <p className="page-stats">Всего задач: {tasks.length}</p>
          </div>

          {!settingsValid && (
            <div
              className="alert-banner error"
              style={{ padding: '8px 14px', cursor: 'pointer' }}
              onClick={() => setShowSettingsModal(true)}
            >
              <AlertTriangle size={16} />
              <span>
                <strong>Внимание:</strong> Заполните настройки получателя и ПВЗ перед планированием покупок
              </span>
            </div>
          )}
        </div>

        {tasks.length === 0 ? (
          <div className="empty-state">
            <div className="empty-icon">
              <ShoppingBag size={28} />
            </div>
            <h2 className="empty-title">Нет запланированных покупок</h2>
            <p className="empty-desc">
              Добавьте ссылку на объявление Авито, выберите время, и система автоматически оформит заказ с
              доставкой в указанный пункт выдачи и оплатой через СБП.
            </p>
            <button className="btn-schedule-main" onClick={openScheduleDialog}>
              <Plus size={18} />
              Запланировать покупку
            </button>
          </div>
        ) : (
          <div className="purchases-list">
            {tasks.map((task) => {
              const isExpanded = expandedTasks.has(task.id);
              return (
                <div className="purchase-card" key={task.id}>
                  {/* Main Block */}
                  <div className="card-main">
                    <div className="item-thumb-wrapper">
                      {task.image ? (
                        <img src={task.image} alt={task.title} className="item-thumb" />
                      ) : (
                        <ShoppingBag size={32} className="item-thumb-placeholder" />
                      )}
                    </div>

                    <div className="item-info">
                      <div className="item-title-row">
                        <a
                          href={task.url}
                          target="_blank"
                          rel="noreferrer"
                          className="item-title"
                          title={task.title}
                        >
                          {task.title}
                        </a>
                        <a
                          href={task.url}
                          target="_blank"
                          rel="noreferrer"
                          style={{ color: 'var(--text-muted)' }}
                        >
                          <ExternalLink size={14} />
                        </a>
                      </div>

                      <div className="item-meta">
                        <div className="item-price">
                          {task.priceText || (task.priceNum ? `${task.priceNum.toLocaleString('ru-RU')} ₽` : 'Цена не указана')}
                        </div>

                        <div className="item-schedule">
                          <Calendar size={14} />
                          <span>
                            {new Date(task.scheduledAt).toLocaleString('ru-RU', {
                              day: '2-digit',
                              month: '2-digit',
                              year: 'numeric',
                              hour: '2-digit',
                              minute: '2-digit',
                              second: '2-digit'
                            })}
                          </span>
                        </div>

                        {/* Status Badge */}
                        {task.status === 'pending' && (
                          <div className="status-badge pending">
                            <Clock size={13} />
                            Ожидает запуска
                          </div>
                        )}
                        {task.status === 'running' && (
                          <div className="status-badge running">
                            <RefreshCw size={13} className="spin" />
                            Выполняется
                          </div>
                        )}
                        {task.status === 'awaiting_payment' && (
                          <div className="status-badge awaiting_payment">
                            <CreditCard size={13} />
                            Ожидает оплаты
                          </div>
                        )}
                        {task.status === 'error' && (
                          <div className="status-badge error" title={task.errorMessage}>
                            <AlertCircle size={13} />
                            Ошибка
                          </div>
                        )}
                      </div>
                    </div>

                    {/* Actions */}
                    <div className="card-actions">
                      <button
                        className="icon-btn run"
                        title="Запустить закупку сейчас"
                        onClick={() => handleRunTask(task.id)}
                        disabled={task.status === 'running'}
                      >
                        <Play size={16} />
                      </button>

                      <button
                        className="icon-btn"
                        title="Редактировать"
                        onClick={() => setEditingTask({ ...task })}
                      >
                        <Edit2 size={16} />
                      </button>

                      <button
                        className="icon-btn delete"
                        title="Удалить"
                        onClick={() => handleDeleteTask(task.id)}
                      >
                        <Trash2 size={16} />
                      </button>

                      <button
                        className="icon-btn expand"
                        title={isExpanded ? 'Свернуть' : 'Развернуть'}
                        onClick={() => toggleExpand(task.id)}
                      >
                        {isExpanded ? <ChevronUp size={18} /> : <ChevronDown size={18} />}
                      </button>
                    </div>
                  </div>

                  {/* QR Code Section inside Card */}
                  {task.qrCode && (
                    <div className="card-qr-section">
                      <div className="qr-image-wrapper">
                        <img src={task.qrCode} alt="СБП QR Код" className="qr-image" />
                      </div>
                      <div className="qr-info">
                        <div className="qr-badge">
                          <Zap size={14} />
                          Оплата по СБП
                        </div>
                        <div className="qr-title">
                          Заказ № {task.orderNumber || 'оформлен'}
                        </div>
                        <p className="qr-desc">
                          Отсканируйте данный QR-код в приложении любого банка для завершения оплаты покупки.
                        </p>
                        {task.paymentAmount && (
                          <div className="qr-amount">Сумма к оплате: {task.paymentAmount}</div>
                        )}
                      </div>
                    </div>
                  )}

                  {/* Expanded Section */}
                  {isExpanded && (
                    <div className="card-expanded">
                      {/* Characteristics */}
                      {task.params && task.params.length > 0 && (
                        <div>
                          <div className="expanded-section-title">Характеристики товара</div>
                          <div className="params-container" style={{ marginTop: '8px' }}>
                            {task.params.map((param, idx) => (
                              <div className="param-tag" key={idx}>
                                <Tag size={12} style={{ display: 'inline', marginRight: '4px' }} />
                                {param}
                              </div>
                            ))}
                          </div>
                        </div>
                      )}

                      {/* Execution Logs */}
                      <div>
                        <div className="expanded-section-title">Логи выполнения автозакупки</div>
                        <div className="logs-terminal" style={{ marginTop: '8px' }}>
                          {task.logs && task.logs.length > 0 ? (
                            task.logs.map((log, idx) => (
                              <div
                                key={idx}
                                className={`log-line ${
                                  log.includes('ОШИБКА') || log.includes('[Ошибка]')
                                    ? 'error'
                                    : log.includes('[УСПЕХ]') || log.includes('выполнена')
                                    ? 'success'
                                    : ''
                                }`}
                              >
                                {log}
                              </div>
                            ))
                          ) : (
                            <div style={{ color: 'var(--text-muted)' }}>Логи отсутствуют</div>
                          )}
                        </div>
                      </div>

                      {/* Error Banner if any */}
                      {task.errorMessage && (
                        <div className="alert-banner error">
                          <AlertCircle size={16} />
                          <span>Причина ошибки: {task.errorMessage}</span>
                        </div>
                      )}

                      {/* Expanded Actions */}
                      <div className="expanded-actions">
                        <button
                          className="btn-danger"
                          onClick={() => handleDeleteTask(task.id)}
                        >
                          <Trash2 size={14} />
                          Удалить задачу
                        </button>
                      </div>
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </main>

      {/* Modal: Settings (Requirements) */}
      {showSettingsModal && (
        <div className="modal-overlay">
          <div className="modal-content">
            <div className="modal-header">
              <h3 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <Settings size={18} />
                Настройки пользователя
              </h3>
              <button
                className="modal-close-btn"
                onClick={() => setShowSettingsModal(false)}
              >
                <X size={20} />
              </button>
            </div>

            <form onSubmit={handleSaveSettings}>
              <div className="modal-body">
                {/* Recipient Section */}
                <div>
                  <div className="settings-section-title">
                    <UserCheck size={16} />
                    Информация о получателе
                  </div>

                  <div className="form-group" style={{ marginBottom: '12px' }}>
                    <label className="form-label">ФИО получателя *</label>
                    <input
                      type="text"
                      className="form-input"
                      placeholder="Петров Иван Александрович"
                      value={settings.recipient?.name || ''}
                      onChange={(e) =>
                        setSettings({
                          ...settings,
                          recipient: { ...settings.recipient, name: e.target.value }
                        })
                      }
                      required
                    />
                  </div>

                  <div className="form-row">
                    <div className="form-group">
                      <label className="form-label">Телефон *</label>
                      <input
                        type="tel"
                        className="form-input"
                        placeholder="+7 993 500-99-25"
                        value={settings.recipient?.phone || ''}
                        onChange={(e) =>
                          setSettings({
                            ...settings,
                            recipient: { ...settings.recipient, phone: e.target.value }
                          })
                        }
                        required
                      />
                    </div>

                    <div className="form-group">
                      <label className="form-label">Электронная почта *</label>
                      <input
                        type="email"
                        className="form-input"
                        placeholder="you@example.com"
                        value={settings.recipient?.email || ''}
                        onChange={(e) =>
                          setSettings({
                            ...settings,
                            recipient: { ...settings.recipient, email: e.target.value }
                          })
                        }
                        required
                      />
                    </div>
                  </div>
                </div>

                {/* Pickup Point Section */}
                {/* Pickup Point Section (Minimalist: Address, Company, One Button) */}
                <div style={{ marginTop: '16px' }}>
                  <div className="settings-section-title">
                    <MapPin size={16} />
                    Пункт выдачи заказа
                  </div>

                  <div className="pvz-minimal-block">
                    <div className="pvz-minimal-details">
                      <div className="pvz-minimal-address">
                        {settings.pickupPoint?.address || 'Пункт выдачи не выбран'}
                      </div>
                      <div className="pvz-minimal-company">
                        Компания: <strong>{providerName(settings.pickupPoint?.provider)}</strong>
                      </div>
                    </div>

                    <button
                      type="button"
                      className="btn-change-pvz-map"
                      onClick={() => setShowPvzMapModal(true)}
                    >
                      <MapPin size={15} />
                      Изменить на карте
                    </button>
                  </div>

                  <input
                    type="hidden"
                    value={settings.pickupPoint?.address || ''}
                    required
                  />
                </div>

                {settingsSaveMsg && (
                  <div className="alert-banner success">
                    <Check size={16} />
                    <span>{settingsSaveMsg}</span>
                  </div>
                )}
              </div>

              <div className="modal-footer">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setShowSettingsModal(false)}
                >
                  Отмена
                </button>
                <button type="submit" className="btn-primary" disabled={savingSettings}>
                  {savingSettings ? (
                    <>
                      <RefreshCw size={16} className="spin" />
                      Сохранение...
                    </>
                  ) : (
                    'Сохранить настройки'
                  )}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Modal: Schedule Purchase */}
      {showScheduleModal && (
        <div className="modal-overlay" onClick={() => setShowScheduleModal(false)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title">Запланировать покупку</h3>
              <button
                className="modal-close-btn"
                onClick={() => setShowScheduleModal(false)}
              >
                <X size={20} />
              </button>
            </div>

            <form onSubmit={handleScheduleSubmit}>
              <div className="modal-body">
                {/* If settings are incomplete, block and warn */}
                {!settingsValid ? (
                  <div
                    className="alert-banner error"
                    style={{ flexDirection: 'column', alignItems: 'flex-start', gap: '8px' }}
                  >
                    <div style={{ display: 'flex', alignItems: 'center', gap: '8px', fontWeight: 600 }}>
                      <AlertTriangle size={18} />
                      Настройки пользователя не заполнены!
                    </div>
                    <div style={{ fontSize: '13px' }}>
                      Для планирования автозакупки необходимо указать данные получателя (ФИО, телефон, почта) и
                      адрес пункта выдачи по умолчанию.
                    </div>
                    <button
                      type="button"
                      className="btn-secondary"
                      style={{ marginTop: '4px' }}
                      onClick={() => setShowSettingsModal(true)}
                    >
                      <Settings size={14} />
                      Заполнить настройки сейчас
                    </button>
                  </div>
                ) : (
                  <div
                    style={{
                      background: 'var(--bg-tertiary)',
                      border: '1px solid var(--border-color)',
                      borderRadius: 'var(--radius-md)',
                      padding: '10px 14px',
                      fontSize: '12px',
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between'
                    }}
                  >
                    <div>
                      <div>
                        <strong>ПВЗ:</strong> {settings.pickupPoint?.address}
                      </div>
                      <div style={{ color: 'var(--text-secondary)', marginTop: '2px' }}>
                        <strong>Получатель:</strong> {settings.recipient?.name} ({settings.recipient?.phone})
                      </div>
                    </div>
                    <div style={{ display: 'flex', gap: '6px' }}>
                      <button
                        type="button"
                        className="btn-secondary"
                        style={{ padding: '4px 8px', fontSize: '11px', display: 'flex', alignItems: 'center', gap: '4px' }}
                        onClick={() => setShowPvzMapModal(true)}
                      >
                        <MapPin size={12} />
                        Карта
                      </button>
                      <button
                        type="button"
                        className="btn-secondary"
                        style={{ padding: '4px 8px', fontSize: '11px' }}
                        onClick={() => setShowSettingsModal(true)}
                      >
                        Изменить
                      </button>
                    </div>
                  </div>
                )}

                <div className="form-group">
                  <label className="form-label">Ссылка на товар Авито</label>
                  <div className="input-with-button">
                    <input
                      type="url"
                      className="form-input"
                      placeholder="https://www.avito.ru/..."
                      value={itemUrl}
                      onChange={(e) => {
                        setItemUrl(e.target.value);
                        setItemCheckError('');
                      }}
                      required
                    />
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => handleCheckItem()}
                      disabled={checkingUrl || !itemUrl}
                    >
                      {checkingUrl ? (
                        <RefreshCw size={14} className="spin" />
                      ) : (
                        'Проверить'
                      )}
                    </button>
                  </div>
                </div>

                {/* Error Banner */}
                {itemCheckError && (
                  <div className="alert-banner error">
                    <ShieldAlert size={16} />
                    <span>{itemCheckError}</span>
                  </div>
                )}

                {/* Checked Item Preview */}
                {checkedItem && (
                  <div className="item-preview-card">
                    {checkedItem.image && (
                      <img
                        src={checkedItem.image}
                        alt="Preview"
                        className="preview-thumb"
                      />
                    )}
                    <div className="preview-details">
                      <div className="preview-title">{checkedItem.title}</div>
                      <div className="preview-price">{checkedItem.priceText}</div>
                      <div style={{ fontSize: '12px', color: 'var(--status-payment)', marginTop: '4px' }}>
                        ✓ Авито Доставка поддерживается
                      </div>
                    </div>
                  </div>
                )}

                <div className="form-group">
                  <label className="form-label">Дата и время автозакупки</label>
                  <input
                    type="datetime-local"
                    className="form-input"
                    value={scheduledAt}
                    onChange={(e) => setScheduledAt(e.target.value)}
                    required
                  />
                  <span style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
                    В указанное время сервис автоматически запустит процедуру покупки.
                  </span>
                </div>
              </div>

              <div className="modal-footer">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setShowScheduleModal(false)}
                >
                  Отмена
                </button>
                <button
                  type="submit"
                  className="btn-primary"
                  disabled={scheduleLoading || checkingUrl || !!itemCheckError || !settingsValid}
                  title={!settingsValid ? 'Сначала заполните настройки пользователя' : ''}
                >
                  {scheduleLoading ? (
                    <>
                      <RefreshCw size={16} className="spin" />
                      Создание...
                    </>
                  ) : (
                    'Запланировать'
                  )}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Modal: Edit Purchase */}
      {editingTask && (
        <div className="modal-overlay" onClick={() => setEditingTask(null)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title">Редактировать покупку</h3>
              <button className="modal-close-btn" onClick={() => setEditingTask(null)}>
                <X size={20} />
              </button>
            </div>

            <form onSubmit={handleEditSubmit}>
              <div className="modal-body">
                <div className="form-group">
                  <label className="form-label">Ссылка на товар</label>
                  <input
                    type="url"
                    className="form-input"
                    value={editingTask.url}
                    onChange={(e) =>
                      setEditingTask({ ...editingTask, url: e.target.value })
                    }
                    required
                  />
                </div>

                <div className="form-group">
                  <label className="form-label">Дата и время закупки</label>
                  <input
                    type="datetime-local"
                    className="form-input"
                    value={
                      editingTask.scheduledAt
                        ? new Date(
                            new Date(editingTask.scheduledAt).getTime() -
                              new Date(editingTask.scheduledAt).getTimezoneOffset() * 60000
                          )
                            .toISOString()
                            .slice(0, 16)
                        : ''
                    }
                    onChange={(e) =>
                      setEditingTask({ ...editingTask, scheduledAt: e.target.value })
                    }
                    required
                  />
                </div>
              </div>

              <div className="modal-footer">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setEditingTask(null)}
                >
                  Отмена
                </button>
                <button type="submit" className="btn-primary">
                  Сохранить
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Modal: Login — one button, the backend browser handles captcha and SMS */}
      {showLoginModal && (
        <div className="modal-overlay" onClick={() => setShowLoginModal(false)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title">Вход в аккаунт Авито</h3>
              <button className="modal-close-btn" onClick={() => setShowLoginModal(false)}>
                <X size={20} />
              </button>
            </div>

            <div className="modal-body">
              <p className="auth-hint">
                Откроется окно Авито. Войдите в аккаунт — пароль, капча и СМС вводятся там. Как только вход
                подтвердится, окно закроется само, а сервис подхватит сессию.
              </p>

              {authState === 'pending' && (
                <div className="auth-pending">
                  <RefreshCw size={16} className="spin" />
                  <span>{authMessage || 'Ожидаю вход в окне Авито…'}</span>
                </div>
              )}

              {authState === 'failed' && authMessage && (
                <div className="alert-banner error">
                  <AlertCircle size={16} />
                  <span>{authMessage}</span>
                </div>
              )}

              {authState === 'success' && (
                <div className="alert-banner success">
                  <CheckCircle2 size={16} />
                  <span>{authMessage || 'Вход выполнен'}</span>
                </div>
              )}
            </div>

            <div className="modal-footer">
              {authState === 'pending' ? (
                <button type="button" className="btn-secondary" onClick={handleAuthCancel}>
                  Отмена
                </button>
              ) : (
                <button type="button" className="btn-secondary" onClick={() => setShowLoginModal(false)}>
                  Закрыть
                </button>
              )}
              <button
                type="button"
                className="btn-primary"
                onClick={handleAuthStart}
                disabled={authLoading || authState === 'pending'}
              >
                {authLoading ? (
                  <>
                    <RefreshCw size={16} className="spin" />
                    Открываю окно…
                  </>
                ) : (
                  'Авторизоваться с помощью Авито'
                )}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: PVZ Map (Requirement 2) */}
      {showPvzMapModal && (
        <PvzYandexMapModal
          initialAddress={settings.pickupPoint?.address}
          onSelectPvz={(point) => {
            setSettings((prev) => ({
              ...prev,
              pickupPoint: {
                address: point.address,
                provider: point.provider || 'pochta',
                terminalNumber: point.terminalNumber || ''
              }
            }));
            setSettingsValid(true);
            setShowPvzMapModal(false);
          }}
          onClose={() => setShowPvzMapModal(false)}
        />
      )}
    </div>
  );
}
