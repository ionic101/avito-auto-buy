import React, { useState, useEffect, useRef, useCallback } from 'react';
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
  LogOut,
  User,
  Plus,
  RefreshCw,
  X,
  ShieldAlert,
  ShoppingBag,
  CreditCard,
  Tag,
  Settings,
  MapPin,
  UserCheck,
  AlertTriangle,
  Check,
  Globe,
  Wallet,
  FolderOpen,
  Navigation,
  GripVertical,
  Moon,
  Sun
} from 'lucide-react';
import PvzYandexMapModal from './PvzYandexMapModal';
import AddressSettingsPage from './AddressSettingsPage';
import MessageDialog from './MessageDialog';
import avitoCartIcon from './assets/avito-cart-white.svg';
import { providerName } from './providers';
import { sortTasks, canMoveTask, holdsQueue, QUEUE_LABELS } from './taskOrder';
import {
  getBootstrap,
  saveTheme,
  openAvitoLogin,
  closeAvitoLogin,
  logoutUser,
  saveSettings,
  checkItem,
  createTask,
  updateTask,
  deleteTask,
  runTaskNow,
  reorderTask,
  recheckQueuePayment,
  verifyAvitoSession,
  refreshProxies,
  updateProxyConfig,
  openDataDir,
  openExternalUrl,
  clearAppCache,
  restartApp,
  listAvitoAddresses,
  writeClientLog,
  subscribeEvents
} from './api';
function toLocalInputValue(dateInput) {
  if (!dateInput) return '';
  const d = dateInput instanceof Date ? dateInput : new Date(dateInput);
  if (Number.isNaN(d.getTime())) {
    return typeof dateInput === 'string' ? dateInput.slice(0, 19) : '';
  }
  const tzOffset = d.getTimezoneOffset() * 60000;
  return new Date(d.getTime() - tzOffset).toISOString().slice(0, 19);
}

function buildImageCandidates(src) {
  if (!src) return [];
  const list = [src];
  const m = src.match(/^(https?:\/\/)(\d+\.img\.avito\.st)(\/.*)$/i);
  if (m) {
    for (const shard of ['10.img.avito.st', '00.img.avito.st', '30.img.avito.st', '70.img.avito.st']) {
      if (shard.toLowerCase() !== m[2].toLowerCase()) {
        list.push(`${m[1]}${shard}${m[3]}`);
      }
    }
  }
  return list;
}

function ItemImage({ src, alt, className }) {
  const candidates = buildImageCandidates(src);
  const [idx, setIdx] = useState(0);
  const [loaded, setLoaded] = useState(false);
  const showReal = Boolean(src) && idx < candidates.length;

  return (
    <div className={`item-img-shell ${className || ''}`}>
      {(!showReal || !loaded) && (
        <img src={avitoCartIcon} alt={alt} className="item-img-fallback" />
      )}
      {showReal && (
        <img
          src={candidates[idx]}
          alt={alt}
          className={`item-img-real ${loaded ? 'is-loaded' : 'is-loading'}`}
          referrerPolicy="no-referrer"
          onLoad={() => setLoaded(true)}
          onError={() => {
            setLoaded(false);
            setIdx((cur) => cur + 1);
          }}
        />
      )}
    </div>
  );
}

const CRITERION_LABELS = {
  best_price: 'Лучшая цена',
  fastest: 'Самый быстрый',
  default: 'По умолчанию Авито'
};

const DEFAULT_SETTINGS = {
  recipient: { name: '', phone: '', email: '' },
  pvzMode: 'manual',
  pvzCriterion: 'best_price',
  pickupPoint: { address: '', provider: 'pochta', terminalNumber: '' },
  deliveryAddress: { id: null, addressText: '' }
};

const DEFAULT_PROXY_STATS = {
  mode: 'hybrid',
  totalFound: 0,
  workingCount: 0,
  failedCount: 0,
  checking: false,
  lastCheckedAt: null,
  customProxies: [],
  workingProxies: [],
  lastError: null
};

export default function App() {
  const [tasks, setTasks] = useState([]);
  const [session, setSession] = useState(null);
  const [settings, setSettings] = useState(DEFAULT_SETTINGS);
  const [settingsValid, setSettingsValid] = useState(false);
  const [logPath, setLogPath] = useState('');
  const [activePage, setActivePage] = useState('main');
  const [reopenSettingsOnBack, setReopenSettingsOnBack] = useState(false);
  const [showSettingsModal, setShowSettingsModal] = useState(false);
  const [savingSettings, setSavingSettings] = useState(false);
  const [settingsSaveMsg, setSettingsSaveMsg] = useState('');
  const [settingsErrorMsg, setSettingsErrorMsg] = useState('');
  const [showPvzMapModal, setShowPvzMapModal] = useState(false);
  const [proxyStats, setProxyStats] = useState(DEFAULT_PROXY_STATS);
  const [showProxyModal, setShowProxyModal] = useState(false);
  const [proxyModeDraft, setProxyModeDraft] = useState('hybrid');
  const [customProxiesText, setCustomProxiesText] = useState('');
  const [savingProxyConfig, setSavingProxyConfig] = useState(false);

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

  // One-button Avito sign-in inside Tauri WebView2
  const [authState, setAuthState] = useState('idle');
  const [authMessage, setAuthMessage] = useState('');
  const [authLoading, setAuthLoading] = useState(false);
  const [sessionExpiredMessage, setSessionExpiredMessage] = useState('');
  const [checkingScheduleReady, setCheckingScheduleReady] = useState(false);
  const [clearingCache, setClearingCache] = useState(false);
  const [showRestartModal, setShowRestartModal] = useState(false);
  const [messages, setMessages] = useState([]);
  const [theme, setTheme] = useState('dark');
  const [themeReady, setThemeReady] = useState(false);
  const [savingTheme, setSavingTheme] = useState(false);
  const [confirmLogout, setConfirmLogout] = useState(false);
  const [loggingOut, setLoggingOut] = useState(false);
  const [deleteTaskTarget, setDeleteTaskTarget] = useState(null);
  const [deletingTask, setDeletingTask] = useState(false);
  const messageSequence = useRef(0);
  const showMessage = useCallback((text) => {
    const id = ++messageSequence.current;
    setMessages((current) => [...current, { id, text: String(text) }]);
  }, []);
  const [showArchive, setShowArchive] = useState(false);
  const [draggedTaskId, setDraggedTaskId] = useState(null);
  const [dropTargetId, setDropTargetId] = useState(null);
  const [reordering, setReordering] = useState(false);
  const [restartingApp, setRestartingApp] = useState(false);
  const [showClearCacheConfirm, setShowClearCacheConfirm] = useState(false);
  const [appVersion, setAppVersion] = useState('1.2.12');
  const [gitHash, setGitHash] = useState('');
  const authStateRef = useRef('idle');
  const showProxyModalRef = useRef(false);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);

  async function toggleTheme() {
    if (!themeReady || savingTheme) return;
    const nextTheme = theme === 'dark' ? 'light' : 'dark';
    setSavingTheme(true);
    try {
      await saveTheme(nextTheme);
      document.documentElement.classList.add('theme-animate');
      setTheme(nextTheme);
    } catch (err) {
      showMessage(`Не удалось сохранить тему: ${String(err)}`);
    } finally {
      setSavingTheme(false);
    }
  }

  useEffect(() => {
    authStateRef.current = authState;
  }, [authState]);

  useEffect(() => {
    showProxyModalRef.current = showProxyModal;
  }, [showProxyModal]);

  useEffect(() => {
    let cleanup = () => {};
    let disposed = false;

    const onWinErr = (ev) => {
      writeClientLog('error', `window.error: ${ev.message || 'unknown'} (${ev.filename || ''}:${ev.lineno || 0})`);
    };
    const onRej = (ev) => {
      const reason = ev?.reason?.message || String(ev?.reason || 'unknown');
      writeClientLog('error', `unhandledrejection: ${reason}`);
    };
    window.addEventListener('error', onWinErr);
    window.addEventListener('unhandledrejection', onRej);

    async function init() {
      try {
        const data = await getBootstrap();
        if (disposed) return;
        if (data.tasks) setTasks(data.tasks);
        if (data.authenticated && data.user) {
          setSession({ user: data.user });
        } else {
          setSession(null);
        }
        if (data.auth) {
          setAuthState(data.auth.state || 'idle');
          setAuthMessage(data.auth.message || '');
          if (data.auth.expired) {
            setSession(null);
            setSessionExpiredMessage(
              data.auth.message || 'Сессия устарела, пожалуйста, войдите в аккаунт авито заново'
            );
          }
        }
        if (data.settings) {
          setSettings({
            ...DEFAULT_SETTINGS,
            ...data.settings,
            recipient: { ...DEFAULT_SETTINGS.recipient, ...data.settings.recipient },
            pickupPoint: { ...DEFAULT_SETTINGS.pickupPoint, ...data.settings.pickupPoint },
            deliveryAddress: { ...DEFAULT_SETTINGS.deliveryAddress, ...data.settings.deliveryAddress }
          });
          setSettingsValid(!!data.settingsValid);
          if (
            data.authenticated &&
            data.user &&
            !data.settings?.deliveryAddress?.id &&
            !data.settings?.deliveryAddress?.addressText?.trim()
          ) {
            listAvitoAddresses()
              .then((res) => {
                if (disposed) return;
                const list = res?.list || [];
                const def = list.find((a) => a.isDefault) || list[0];
                if (def) {
                  setSettings((prev) => {
                    if (prev.deliveryAddress?.id || prev.deliveryAddress?.addressText?.trim()) return prev;
                    return { ...prev, deliveryAddress: { id: def.id, addressText: def.fullText } };
                  });
                }
              })
              .catch(() => {});
          }
        }
        if (data.logPath) setLogPath(data.logPath);
        setTheme(data.theme === 'light' ? 'light' : 'dark');
        setThemeReady(true);
        if (data.appVersion) setAppVersion(data.appVersion);
        if (data.gitHash) setGitHash(data.gitHash);
        if (data.proxyStats) {
          setProxyStats(data.proxyStats);
          setProxyModeDraft(data.proxyStats.mode || 'hybrid');
          setCustomProxiesText((data.proxyStats.customProxies || []).join('\n'));
        }
      } catch (err) {
        console.error('Bootstrap failed:', err);
        writeClientLog('error', `Bootstrap failed: ${err?.message || err}`);
      }
      const unsub = await subscribeEvents({
        onAuthState: (payload) => {
          if (!payload) return;
          setAuthState(payload.state || 'idle');
          setAuthMessage(payload.message || '');
          if (payload.state === 'success' && payload.user) {
            setSession({ user: payload.user });
            setShowLoginModal(false);
            setSessionExpiredMessage('');
            listAvitoAddresses()
              .then((res) => {
                const list = res?.list || [];
                const def = list.find((a) => a.isDefault) || list[0];
                if (def) {
                  setSettings((prev) => {
                    if (prev.deliveryAddress?.id || prev.deliveryAddress?.addressText?.trim()) return prev;
                    return { ...prev, deliveryAddress: { id: def.id, addressText: def.fullText } };
                  });
                }
              })
              .catch(() => {});
          } else if (payload.state === 'idle' && !payload.user) {
            setSession(null);
            if (payload.expired) {
              setSessionExpiredMessage(
                payload.message || 'Сессия устарела, пожалуйста, войдите в аккаунт авито заново'
              );
            }
          }
        },
        onSessionExpired: (payload) => {
          setSession(null);
          setSessionExpiredMessage(
            payload?.message || 'Сессия устарела, пожалуйста, войдите в аккаунт авито заново'
          );
        },
        onLoginOpened: () => {
          setAuthState('pending');
          setAuthMessage('Окно входа Авито открыто. Войдите в аккаунт — окно закроется само.');
        },
        onLoginClosed: () => {
          setTimeout(() => {
            if (authStateRef.current === 'pending') {
              setAuthState('idle');
              setAuthMessage('Окно входа закрыто. Можно попробовать снова.');
            }
          }, 1200);
        },
        onSettingsUpdated: (payload) => {
          if (payload?.settings) {
            setSettings({
              ...DEFAULT_SETTINGS,
              ...payload.settings,
              recipient: { ...DEFAULT_SETTINGS.recipient, ...payload.settings.recipient },
              pickupPoint: { ...DEFAULT_SETTINGS.pickupPoint, ...payload.settings.pickupPoint },
              deliveryAddress: { ...DEFAULT_SETTINGS.deliveryAddress, ...payload.settings.deliveryAddress }
            });
            setSettingsValid(!!payload.isValid);
          }
        },
        onTaskAdded: (payload) => {
          if (payload?.task) {
            setTasks((prev) => [payload.task, ...prev.filter((t) => t.id !== payload.task.id)]);
          }
        },
        onTaskUpdated: (payload) => {
          if (payload?.task) {
            setTasks((prev) => prev.map((t) => (t.id === payload.task.id ? payload.task : t)));
          }
        },
        onTasksReordered: (payload) => {
          if (payload?.tasks) setTasks((prev) => prev.map((task) => {
            const updated = payload.tasks.find((t) => t.id === task.id);
            return updated ? { ...task, position: updated.position } : task;
          }));
        },
        onTaskDeleted: (payload) => {
          if (payload?.taskId) {
            setTasks((prev) => prev.filter((t) => t.id !== payload.taskId));
          }
        },
        onTaskLog: (payload) => {
          if (!payload?.taskId) return;
          setTasks((prev) =>
            prev.map((t) => {
              if (t.id === payload.taskId) {
                const logs = t.logs ? [...t.logs, payload.log] : [payload.log];
                return { ...t, logs };
              }
              return t;
            })
          );
        },
        onProxyStats: (stats) => {
          if (!stats) return;
          setProxyStats(stats);
          if (!showProxyModalRef.current) {
            setProxyModeDraft(stats.mode || 'hybrid');
            setCustomProxiesText((stats.customProxies || []).join('\n'));
          }
        }
      });

      if (disposed) unsub();
      else cleanup = unsub;
    }

    init().catch((err) => console.error('Tauri init error:', err));

    return () => {
      disposed = true;
      window.removeEventListener('error', onWinErr);
      window.removeEventListener('unhandledrejection', onRej);
      cleanup();
    };
  }, []);

  async function syncDefaultDeliveryAddressIfMissing() {
    if (!session?.user) return null;
    if (settings.deliveryAddress?.id || settings.deliveryAddress?.addressText?.trim()) {
      return settings.deliveryAddress;
    }
    try {
      const res = await listAvitoAddresses();
      const list = res?.list || [];
      const def = list.find((a) => a.isDefault) || list[0];
      if (def) {
        const addr = { id: def.id, addressText: def.fullText };
        setSettings((prev) => {
          if (prev.deliveryAddress?.id || prev.deliveryAddress?.addressText?.trim()) return prev;
          return { ...prev, deliveryAddress: addr };
        });
        return addr;
      }
    } catch (err) {
      console.warn('Auto-resolve Avito address failed:', err);
    }
    return null;
  }

  function openSettingsModal() {
    setSettingsErrorMsg('');
    setSettingsSaveMsg('');
    setShowSettingsModal(true);
    if (settings.pvzMode === 'auto') {
      syncDefaultDeliveryAddressIfMissing();
    }
  }

  async function handleSaveSettings(e) {
    e.preventDefault();
    setSettingsErrorMsg('');
    setSettingsSaveMsg('');

    let currentSettings = { ...settings };
    if (
      currentSettings.pvzMode === 'auto' &&
      !currentSettings.deliveryAddress?.id &&
      !currentSettings.deliveryAddress?.addressText?.trim()
    ) {
      const resolvedAddr = await syncDefaultDeliveryAddressIfMissing();
      if (resolvedAddr) {
        currentSettings = {
          ...currentSettings,
          deliveryAddress: resolvedAddr
        };
      }
    }

    if (currentSettings.pvzMode === 'manual' && !currentSettings.pickupPoint?.address?.trim()) {
      setSettingsErrorMsg('Выберите пункт выдачи на карте.');
      return;
    }
    if (
      currentSettings.pvzMode === 'auto' &&
      !currentSettings.deliveryAddress?.id &&
      !currentSettings.deliveryAddress?.addressText?.trim()
    ) {
      setSettingsErrorMsg('Для автовыбора ПВЗ укажите ваш адрес доставки.');
      return;
    }
    setSavingSettings(true);
    try {
      const res = await saveSettings(currentSettings);
      setSettingsValid(!!res.isValid);
      setSettingsSaveMsg('Настройки успешно сохранены!');
      setTimeout(() => {
        setShowSettingsModal(false);
        setSettingsSaveMsg('');
      }, 750);
    } catch (err) {
      setSettingsErrorMsg(typeof err === 'string' ? err : err?.message || 'Ошибка при сохранении настроек');
    } finally {
      setSavingSettings(false);
    }
  }

  function openAddressPage(fromSettings = false) {
    setReopenSettingsOnBack(fromSettings);
    setShowSettingsModal(false);
    setActivePage('address');
  }
  async function handleAuthStart() {
    setAuthLoading(true);
    setAuthMessage('');
    try {
      await openAvitoLogin();
      setAuthState('pending');
      setAuthMessage('Окно входа Авито открыто. Войдите в аккаунт — окно закроется само.');
    } catch (err) {
      setAuthState('failed');
      setAuthMessage(typeof err === 'string' ? err : err?.message || 'Не удалось открыть окно входа');
    } finally {
      setAuthLoading(false);
    }
  }

  async function handleAuthCancel() {
    try {
      await closeAvitoLogin();
    } catch (err) {
      console.error('Close login window error:', err);
    }
    setAuthState('idle');
    setAuthMessage('');
  }

  async function handleLogout() {
    if (loggingOut) return;
    setLoggingOut(true);
    try {
      await logoutUser();
      setConfirmLogout(false);
      setSession(null);
      setShowUserMenu(false);
    } catch (e) {
      console.error('Logout error:', e);
    } finally {
      setLoggingOut(false);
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
      const item = await checkItem(url);
      if (!item || !item.isDeliverySupported) {
        setItemCheckError('Данный товар не поддерживает Авито доставку');
        setCheckedItem(null);
      } else {
        setCheckedItem(item);
      }
    } catch (err) {
      setItemCheckError(typeof err === 'string' ? err : err?.message || 'Не удалось проверить товар');
    } finally {
      setCheckingUrl(false);
    }
  }

  // Schedule task
  async function handleScheduleSubmit(e) {
    e.preventDefault();
    if (!settingsValid) {
      showMessage('Перед планированием закупки необходимо заполнить настройки пользователя (получатель и пункт выдачи)!');
      setShowSettingsModal(true);
      return;
    }

    if (!itemUrl || !scheduledAt) {
      showMessage('Заполните ссылку на товар и время закупки');
      return;
    }

    setScheduleLoading(true);
    try {
      let currentItemInfo = checkedItem;
      if (!currentItemInfo) {
        const checked = await checkItem(itemUrl);
        if (!checked?.isDeliverySupported) {
          setItemCheckError('Данный товар не поддерживает Авито доставку');
          setScheduleLoading(false);
          return;
        }
        currentItemInfo = checked;
      }

      await createTask({
        url: itemUrl,
        scheduledAt,
        itemInfo: currentItemInfo
      });

      setShowScheduleModal(false);
      setItemUrl('');
      setScheduledAt('');
      setCheckedItem(null);
      setItemCheckError('');
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка при создании задачи');
    } finally {
      setScheduleLoading(false);
    }
  }

  // Edit task
  async function handleEditSubmit(e) {
    e.preventDefault();
    if (!editingTask) return;

    try {
      await updateTask({
        id: editingTask.id,
        scheduledAt: editingTask.scheduledAt,
        url: editingTask.url
      });
      setEditingTask(null);
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка обновления задачи');
    }
  }

  // Delete task
  function handleDeleteTask(taskId) {
    setDeleteTaskTarget(taskId);
  }

  async function handleConfirmDeleteTask() {
    if (!deleteTaskTarget || deletingTask) return;
    setDeletingTask(true);
    try {
      await deleteTask(deleteTaskTarget);
      setDeleteTaskTarget(null);
    } catch (err) {
      setDeleteTaskTarget(null);
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка удаления');
    } finally {
      setDeletingTask(false);
    }
  }

  // Run task immediately
  async function handleRunTask(taskId) {
    try {
      await runTaskNow(taskId);
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка запуска');
    }
  }

  async function handleMoveTask(id, targetId) {
    if (reordering || !canMoveTask(tasks, id, targetId)) return;
    setReordering(true);
    setDraggedTaskId(null);
    setDropTargetId(null);
    try {
      const ordered = await reorderTask(id, targetId);
      setTasks((current) => current.map((task) => {
        const updated = ordered.find((candidate) => candidate.id === task.id);
        return updated ? { ...task, position: updated.position } : task;
      }));
    }
    catch (err) { showMessage(typeof err === 'string' ? err : err?.message || 'Не удалось изменить порядок'); }
    finally { setReordering(false); }
  }

  // Open Proxy modal
  function openProxyModal() {
    setProxyModeDraft(proxyStats.mode || 'hybrid');
    setCustomProxiesText((proxyStats.customProxies || []).join('\n'));
    setShowProxyModal(true);
  }

  async function handleSaveProxyConfig(e) {
    e.preventDefault();
    setSavingProxyConfig(true);
    try {
      const list = customProxiesText
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
      const updated = await updateProxyConfig(proxyModeDraft, list);
      setProxyStats(updated);
      setShowProxyModal(false);
      if (list.length > 0 && proxyModeDraft !== 'direct_only') {
        refreshProxies().catch((err) => console.error('Background proxy refresh error:', err));
      }
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка сохранения настроек прокси');
    } finally {
      setSavingProxyConfig(false);
    }
  }

  async function handleRefreshProxies() {
    try {
      const list = customProxiesText
        .split(/\r?\n/)
        .map((s) => s.trim())
        .filter(Boolean);
      // Persist any newly pasted custom proxies before running refresh
      await updateProxyConfig(proxyModeDraft, list);
      const updated = await refreshProxies();
      setProxyStats(updated);
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Ошибка проверки прокси');
    }
  }

  function toggleExpand(taskId) {
    setExpandedTasks((prev) => {
      const next = new Set(prev);
      if (next.has(taskId)) next.delete(taskId);
      else next.add(taskId);
      return next;
    });
  }

  async function openScheduleDialog() {
    if (checkingScheduleReady) return;

    // 1. Сначала проверяем заполненность всех настроек
    if (!settingsValid) {
      setSettingsErrorMsg(
        'Перед планированием покупки заполните все обязательные настройки получателя и ПВЗ/адреса.'
      );
      setSettingsSaveMsg('');
      setShowSettingsModal(true);
      return;
    }

    // 2. Затем проверяем работоспособность токена (при необходимости обновляем через rt)
    setCheckingScheduleReady(true);
    try {
      const res = await verifyAvitoSession();
      if (!res || res.state !== 'success') {
        setSession(null);
        if (res?.expired) {
          setSessionExpiredMessage(
            res.message || 'Сессия устарела, пожалуйста, войдите в аккаунт авито заново'
          );
        } else {
          setShowLoginModal(true);
        }
        return;
      }
    } catch (err) {
      showMessage(typeof err === 'string' ? err : err?.message || 'Не удалось проверить сессию Авито');
      return;
    } finally {
      setCheckingScheduleReady(false);
    }

    // 3. Отображаем окно настройки запланированной покупки
    const nextTime = new Date(Date.now() + 5 * 60 * 1000);
    setScheduledAt(toLocalInputValue(nextTime));
    setItemUrl('');
    setCheckedItem(null);
    setItemCheckError('');
    setShowScheduleModal(true);
  }

  async function handleClearCache() {
    if (clearingCache) return;
    setClearingCache(true);
    setSettingsErrorMsg('');
    try {
      await clearAppCache();
      setTasks([]);
      setSession(null);
      setSettings({ ...DEFAULT_SETTINGS });
      setExpandedTasks(new Set());
      setShowClearCacheConfirm(false);
      setShowSettingsModal(false);
      setShowRestartModal(true);
    } catch (err) {
      setSettingsErrorMsg(typeof err === 'string' ? err : err?.message || 'Не удалось очистить кэш');
      setShowClearCacheConfirm(false);
    } finally {
      setClearingCache(false);
    }
  }

  async function handleRestartApp() {
    if (restartingApp) return;
    setRestartingApp(true);
    try {
      await restartApp();
    } catch (err) {
      setRestartingApp(false);
      showMessage(typeof err === 'string' ? err : err?.message || 'Не удалось перезапустить приложение');
    }
  }
  const orderedTasks = sortTasks(tasks);
  const activeTasks = orderedTasks.filter((task) => !task.archived);
  const archivedTasks = orderedTasks.filter((task) => task.archived);
  const visibleTasks = showArchive ? orderedTasks : activeTasks;
  const firstArchivedId = archivedTasks[0]?.id;
  const visibleGroups = [];
  for (const task of visibleTasks) {
    const previous = visibleGroups[visibleGroups.length - 1];
    const time = new Date(task.scheduledAt).getTime();
    if (previous && previous.time === time && previous.archived === !!task.archived) {
      previous.tasks.push(task);
    } else {
      visibleGroups.push({ time, archived: !!task.archived, tasks: [task] });
    }
  }
  const archiveToggle = archivedTasks.length > 0 && (
    <button className="archive-toggle" onClick={() => setShowArchive((value) => !value)} aria-expanded={showArchive}>
      {showArchive ? <ChevronUp size={18} /> : <ChevronDown size={18} />}
      Архив покупок ({archivedTasks.length})
    </button>
  );
  const hasCustomProxies = (proxyStats.customProxies?.length || 0) > 0;
  const proxyDotClass = proxyStats.checking
    ? 'checking'
    : proxyStats.mode === 'direct_only' || !hasCustomProxies
    ? ''
    : proxyStats.workingCount > 0
    ? 'ok'
    : 'warn';

  return (
    <div className="app-container">
      {/* Header */}
      <header className="app-header">
        <div className="brand">
          <div className="brand-logo">
            <img src={avitoCartIcon} alt="AvitoAutoBuy" className="brand-logo-img" />
          </div>
          <div className="brand-text">
            AvitoAutoBuy
          </div>
          <span
            className="brand-version"
            title={`Версия ${appVersion}${gitHash ? ` (${gitHash})` : ''}`}
          >
            v{appVersion}
          </span>
          <button type="button" className="theme-toggle" role="switch"
            aria-label="Светлая тема" aria-checked={theme === 'light'}
            title={theme === 'dark' ? 'Включить светлую тему' : 'Включить тёмную тему'}
            disabled={!themeReady || savingTheme || showRestartModal} onClick={toggleTheme}>
            <span className="theme-toggle-thumb" aria-hidden="true">
              <Moon className="theme-toggle-icon theme-toggle-moon" size={14} strokeWidth={2.2} />
              <Sun className="theme-toggle-icon theme-toggle-sun" size={14} strokeWidth={2.2} />
            </span>
          </button>
        </div>

        <div className="header-right">
          <button
            className="btn-schedule-main"
            onClick={openScheduleDialog}
            disabled={checkingScheduleReady}
          >
            {checkingScheduleReady ? <RefreshCw size={15} className="spin" /> : <Plus size={16} />}
            <span>{checkingScheduleReady ? 'Проверка сессии...' : 'Запланировать покупку'}</span>
          </button>
          <button
            className="btn-proxy-header"
            onClick={openProxyModal}
            title="Настройки прокси и статус пула"
          >
            <Globe size={16} />
            <span>Прокси</span>
            <span className={`proxy-status-dot ${proxyDotClass}`} />
            <span style={{ fontSize: '12px', color: 'var(--text-secondary)' }}>
              {proxyStats.checking
                ? `Проверка… (${proxyStats.workingCount || 0} раб.)`
                : proxyStats.mode === 'direct_only'
                ? 'Выкл'
                : !hasCustomProxies
                ? 'Не заданы'
                : `${proxyStats.workingCount} раб.`}
            </span>
          </button>

          {/* Settings Button */}
          <button
            className="btn-settings-header"
            onClick={openSettingsModal}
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
                <span>{session.user.name || 'Пользователь'}</span>
              </button>

              {showUserMenu && (
                <div className="user-dropdown">
                  {session.user.phone && (
                    <>
                      <div style={{ padding: '8px 12px', fontSize: '12px', color: 'var(--text-muted)' }}>
                        {session.user.phone}
                      </div>
                      <hr style={{ borderColor: 'var(--border-color)', margin: '4px 0' }} />
                    </>
                  )}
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
                  <button className="user-dropdown-item logout" onClick={() => setConfirmLogout(true)}>
                    <LogOut size={16} />
                    Выйти
                  </button>
                </div>
              )}
            </div>
          ) : (
            <button
              className="btn-secondary btn-login-header"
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
        {activePage === 'address' ? (
          <AddressSettingsPage
            authenticated={!!(session && session.user)}
            selectedAddress={settings.deliveryAddress}
            onOpenLogin={() => {
              setAuthState('idle');
              setAuthMessage('');
              setShowLoginModal(true);
            }}
            onSelectAddress={async (addr) => {
              const nextSettings = {
                ...settings,
                pvzMode: 'auto',
                deliveryAddress: addr
              };
              setSettings(nextSettings);
              try {
                const res = await saveSettings(nextSettings);
                setSettingsValid(!!res?.isValid);
              } catch (err) {
                console.error('Failed saving delivery address:', err);
              }
            }}
            onAddressDeleted={async (deletedId, remainingList) => {
              if (settings.deliveryAddress?.id !== deletedId) return;
              const fallback = remainingList.find((a) => a.isDefault) || remainingList[0];
              const nextAddr = fallback
                ? { id: fallback.id, addressText: fallback.fullText }
                : { id: null, addressText: '' };
              const nextSettings = {
                ...settings,
                deliveryAddress: nextAddr
              };
              setSettings(nextSettings);
              try {
                const res = await saveSettings(nextSettings);
                setSettingsValid(!!res?.isValid);
              } catch (err) {
                console.error('Failed updating address after delete:', err);
              }
            }}
            onBack={() => {
              setActivePage('main');
              if (reopenSettingsOnBack) {
                setShowSettingsModal(true);
                setReopenSettingsOnBack(false);
              }
            }}
          />
        ) : (
          <>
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
                <strong>Внимание:</strong> Заполните настройки получателя и доставки перед планированием покупок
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
              Добавьте ссылку на объявление Авито, выберите точное время (до секунды), и система автоматически оформит
              заказ и оплатит его с баланса Авито Кошелька.
            </p>
            <button
              className="btn-schedule-main"
              onClick={openScheduleDialog}
              disabled={checkingScheduleReady}
            >
              {checkingScheduleReady ? <RefreshCw size={16} className="spin" /> : <Plus size={18} />}
              <span>{checkingScheduleReady ? 'Проверка сессии...' : 'Запланировать покупку'}</span>
            </button>
          </div>
        ) : (
          <div className="purchases-list">
            {visibleGroups.map((group) => (
              <React.Fragment key={String(group.archived) + '-' + group.time}>
                {group.tasks[0].id === firstArchivedId && archiveToggle}
                <div className={'purchase-group' + (group.tasks.length > 1 ? ' purchase-group-framed' : '')}>
            {group.tasks.map((task) => {
              const isExpanded = expandedTasks.has(task.id);
              return (
                <React.Fragment key={task.id}>
                <div className={'purchase-card ' + (dropTargetId === task.id ? 'drop-target' : '')}
                  onDragOver={(event) => {
                    if (canMoveTask(tasks, draggedTaskId, task.id)) {
                      event.preventDefault();
                      event.dataTransfer.dropEffect = 'move';
                      setDropTargetId(task.id);
                    } else { event.dataTransfer.dropEffect = 'none'; }
                  }}
                  onDragLeave={(event) => {
                    // dragleave bubbles when entering a child (image, text, button).
                    // WebView2 may omit relatedTarget, so also check the pointer.
                    const hovered = document.elementFromPoint(event.clientX, event.clientY);
                    if (event.currentTarget.contains(event.relatedTarget)
                      || event.currentTarget.contains(hovered)) return;
                    setDropTargetId((current) => current === task.id ? null : current);
                  }}
                  onDrop={(event) => { event.preventDefault(); handleMoveTask(draggedTaskId, task.id); }}
                >
                  <div className="card-main">
                    {!task.archived && <button className="task-drag-handle"
                      draggable={task.status === 'pending' && !reordering}
                      disabled={task.status !== 'pending' || reordering}
                      title="Перетащить в пределах одинакового времени запуска"
                      aria-label="Изменить порядок покупки"
                      onDragStart={(event) => {
                        setDraggedTaskId(task.id);
                        event.dataTransfer.effectAllowed = 'move';
                        event.dataTransfer.setData('text/plain', task.id);
                      }}
                      onDragEnd={() => { setDraggedTaskId(null); setDropTargetId(null); }}
                    ><GripVertical size={18} /></button>}
                    <div className="item-thumb-wrapper">
                      <ItemImage
                        key={task.image || task.id}
                        src={task.image}
                        alt={task.title}
                        className="item-thumb"
                      />
                    </div>

                    <div className="item-info">
                      <div className="item-title-row">
                        <span className="item-title" title={task.title}>
                          {task.title}
                        </span>
                        <button
                          type="button"
                          className="item-external-btn"
                          title="Открыть объявление в браузере"
                          onClick={() => openExternalUrl(task.url).catch((err) => showMessage(String(err)))}
                        >
                          <ExternalLink size={14} />
                        </button>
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

                        {!task.archived && <div className="purchase-position">
                          № {activeTasks.filter((t) => t.scheduledAt === task.scheduledAt).findIndex((t) => t.id === task.id) + 1} в группе
                        </div>}
                        {QUEUE_LABELS[task.queueState] && <div className={'status-badge queue ' + task.queueState}>
                          <Clock size={13} />{QUEUE_LABELS[task.queueState]}
                        </div>}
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
                        {task.status === 'paid' && (
                          <div className="status-badge paid">
                            <CheckCircle2 size={13} />
                            Оплачено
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

                    <div className="card-actions">
                      {task.status === 'error' && holdsQueue(task) && <button
                        className="icon-btn" title="Проверить оплату и освободить очередь"
                        onClick={async () => {
                          try { await recheckQueuePayment(task.id); }
                          catch (err) { showMessage(typeof err === 'string' ? err : err?.message || 'Оплата не подтверждена'); }
                        }}
                      ><CreditCard size={16} /></button>}
                      <button
                        className="icon-btn run"
                        title="Запустить закупку сейчас"
                        onClick={() => handleRunTask(task.id)}
                        disabled={task.status === 'running' || task.status === 'paid' || holdsQueue(task)}
                      >
                        <Play size={16} />
                      </button>

                      <button
                        className="icon-btn"
                        title="Редактировать"
                        onClick={() => setEditingTask({ ...task, scheduledAt: toLocalInputValue(task.scheduledAt) })}
                        disabled={task.status === 'running' || task.status === 'paid' || task.status === 'awaiting_payment' || holdsQueue(task)}
                      >
                        <Edit2 size={16} />
                      </button>

                      <button
                        className="icon-btn delete"
                        title="Удалить"
                        disabled={task.status === 'running' || holdsQueue(task)}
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

                  {task.status === 'paid' && (task.orderNumber || task.paymentAmount) && (
                    <div className="card-wallet-paid">
                      <div className="wallet-paid-badge">
                        <Wallet size={14} />
                        Оплачено Авито Кошельком
                      </div>
                      <div className="wallet-paid-details">
                        <span>Заказ № {task.orderNumber || 'оформлен'}</span>
                        {task.paymentAmount && <strong>Списано: {task.paymentAmount}</strong>}
                      </div>
                    </div>
                  )}

                  {task.status === 'error' && task.orderNumber && (
                    <div className="card-wallet-unpaid">
                      <div className="wallet-unpaid-badge">
                        <AlertCircle size={14} />
                        Заказ создан на Авито (требует оплаты в «Мои заказы»)
                      </div>
                      <div className="wallet-paid-details">
                        <span>Заказ № {task.orderNumber}</span>
                        {task.paymentAmount && <strong>К оплате: {task.paymentAmount}</strong>}
                      </div>
                    </div>
                  )}

                  {task.qrCode && (
                    <div className="card-qr-section">
                      <div className="qr-image-wrapper">
                        <img src={task.qrCode} alt="СБП QR Код" className="qr-image" />
                      </div>
                      <div className="qr-info">
                        <div className="qr-badge">
                          <CreditCard size={14} />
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
                  {isExpanded && (
                    <div className="card-expanded">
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

                      {task.errorMessage && (
                        <div className="alert-banner error">
                          <AlertCircle size={16} />
                          <span>Причина ошибки: {task.errorMessage}</span>
                        </div>
                      )}

                      <div className="expanded-actions">
                        <button className="btn-danger" disabled={task.status === 'running' || holdsQueue(task)} onClick={() => handleDeleteTask(task.id)}>
                          <Trash2 size={14} />
                          Удалить задачу
                        </button>
                      </div>
                    </div>
                  )}
                </div>
                </React.Fragment>
              );
            })}
                </div>
              </React.Fragment>
            ))}
            {!showArchive && archiveToggle}
          </div>
        )}
          </>
        )}
      </main>

      {/* Modal: Proxy Settings & Pool Stats */}
      {showProxyModal && (
        <div className="modal-overlay" onClick={() => setShowProxyModal(false)}>
          <div className="modal-content" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <Globe size={18} />
                Настройки прокси
              </h3>
              <button className="modal-close-btn" onClick={() => setShowProxyModal(false)}>
                <X size={20} />
              </button>
            </div>

            <form onSubmit={handleSaveProxyConfig}>
              <div className="modal-body">
                <div className="proxy-stats-grid">
                  <div className="proxy-stat-box">
                    <span className="proxy-stat-label">Указано</span>
                    <span className="proxy-stat-value">{proxyStats.totalFound || 0}</span>
                  </div>
                  <div className="proxy-stat-box">
                    <span className="proxy-stat-label">Рабочих</span>
                    <span className="proxy-stat-value ok">{proxyStats.workingCount || 0}</span>
                  </div>
                  <div className="proxy-stat-box">
                    <span className="proxy-stat-label">Не рабочих</span>
                    <span className="proxy-stat-value err">{proxyStats.failedCount || 0}</span>
                  </div>
                </div>

                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    gap: '12px',
                    fontSize: '12px',
                    color: 'var(--text-secondary)'
                  }}
                >
                  <span>
                    Последняя проверка:{' '}
                    {proxyStats.lastCheckedAt
                      ? new Date(proxyStats.lastCheckedAt).toLocaleString('ru-RU', {
                          day: '2-digit',
                          month: '2-digit',
                          hour: '2-digit',
                          minute: '2-digit',
                          second: '2-digit'
                        })
                      : 'ещё не выполнялась'}
                  </span>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={handleRefreshProxies}
                    disabled={proxyStats.checking || !customProxiesText.trim()}
                  >
                    <RefreshCw size={14} className={proxyStats.checking ? 'spin' : ''} />
                    {proxyStats.checking
                      ? `Проверка… (${(proxyStats.workingCount || 0) + (proxyStats.failedCount || 0)}/${proxyStats.totalFound || 0})`
                      : 'Проверить сейчас'}
                  </button>
                </div>

                {proxyStats.lastError && (
                  <div className="alert-banner error">
                    <AlertCircle size={16} />
                    <span>{proxyStats.lastError}</span>
                  </div>
                )}

                <div className="form-group">
                  <label className="form-label">Режим работы</label>
                  <select
                    className="form-input"
                    value={proxyModeDraft}
                    onChange={(e) => setProxyModeDraft(e.target.value)}
                  >
                    <option value="hybrid">Гибридный: напрямую, прокси при блокировке (429/403)</option>
                    <option value="proxy_first">Сначала прокси, при отказе — напрямую</option>
                    <option value="direct_only">Только напрямую (без прокси)</option>
                  </select>
                </div>

                <div className="form-group">
                  <label className="form-label">Свои прокси (по одному в строке)</label>
                  <textarea
                    className="form-input proxy-textarea"
                    placeholder={'http://user:pass@host:port\nsocks5://user:pass@host:port\nhttp://user:pass@pool.host:10000-10049\nip:port:user:pass'}
                    value={customProxiesText}
                    onChange={(e) => setCustomProxiesText(e.target.value)}
                  />
                  <span style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
                    Поддерживаются HTTP/HTTPS и SOCKS5 (в т.ч. с авторизацией и диапазоном портов вроде{' '}
                    <code>:10000-10999</code>, до 2000 на строку). Введённые прокси автоматически проверяются на
                    доступ к Авито и API без блокировки QRATOR.
                  </span>
                </div>
              </div>

              <div className="modal-footer">
                <button
                  type="button"
                  className="btn-secondary"
                  onClick={() => setShowProxyModal(false)}
                >
                  Закрыть
                </button>
                <button type="submit" className="btn-primary" disabled={savingProxyConfig}>
                  {savingProxyConfig ? 'Сохранение…' : 'Сохранить'}
                </button>
              </div>
            </form>
          </div>
        </div>
      )}

      {/* Modal: Settings */}
      {showSettingsModal && (
        <div className="modal-overlay">
          <div className="modal-content settings-modal-content">
            <div className="modal-header">
              <h3 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <Settings size={18} />
                Настройки пользователя
              </h3>
              <button className="modal-close-btn" onClick={() => setShowSettingsModal(false)}>
                <X size={20} />
              </button>
            </div>

            <form className="settings-modal-form" onSubmit={handleSaveSettings}>
              <div className="modal-body settings-modal-body">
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

                <div style={{ marginTop: '16px' }}>
                  <div className="settings-section-title">
                    <MapPin size={16} />
                    Выбор пункта выдачи (ПВЗ)
                  </div>

                  <div className="pvz-mode-tabs">
                    <button
                      type="button"
                      className={`pvz-mode-btn ${settings.pvzMode !== 'auto' ? 'active' : ''}`}
                      onClick={() => {
                        setSettingsErrorMsg('');
                        setSettings({ ...settings, pvzMode: 'manual' });
                      }}
                    >
                      <MapPin size={15} />
                      Зафиксировать на карте
                    </button>
                    <button
                      type="button"
                      className={`pvz-mode-btn ${settings.pvzMode === 'auto' ? 'active' : ''}`}
                      onClick={() => {
                        setSettingsErrorMsg('');
                        setSettings((prev) => ({ ...prev, pvzMode: 'auto' }));
                        syncDefaultDeliveryAddressIfMissing();
                      }}
                    >
                      <Navigation size={15} />
                      Автовыбор Авито
                    </button>
                  </div>

                  {settings.pvzMode !== 'auto' ? (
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
                  ) : (
                    <div className="pvz-auto-box">
                      <div className="form-group">
                        <label className="form-label">Критерий автовыбора ПВЗ</label>
                        <select
                          className="form-input"
                          value={settings.pvzCriterion || 'best_price'}
                          onChange={(e) =>
                            setSettings({ ...settings, pvzCriterion: e.target.value })
                          }
                        >
                          <option value="best_price">Лучшая цена</option>
                          <option value="fastest">Самый быстрый</option>
                          <option value="default">По умолчанию Авито</option>
                        </select>
                      </div>

                      <div className="pvz-minimal-block">
                        <div className="pvz-minimal-details">
                          <div className="pvz-minimal-address">
                            {settings.deliveryAddress?.addressText || 'Адрес доставки не выбран'}
                          </div>
                          <div className="pvz-minimal-company">
                            {settings.deliveryAddress?.addressText
                              ? 'Адрес для автовыбора ПВЗ'
                              : 'Укажите свой адрес на странице адресов'}
                          </div>
                        </div>

                        <button
                          type="button"
                          className="btn-change-pvz-map"
                          onClick={() => openAddressPage(true)}
                        >
                          <Navigation size={15} />
                          Настроить адрес
                        </button>
                      </div>
                    </div>
                  )}
                </div>

                <div className="settings-logs-row">
                  <div style={{ minWidth: 0 }}>
                    <div className="form-label" style={{ marginBottom: '2px' }}>
                      Логи приложения (AppData)
                    </div>
                    <div className="settings-log-path" title={logPath}>
                      {logPath || '%APPDATA%\\AvitoAutoBuy\\app.log'}
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn-secondary"
                    onClick={() => openDataDir().catch((err) => showMessage(String(err)))}
                  >
                    <FolderOpen size={14} />
                    Открыть папку
                  </button>
                </div>

                <div className="settings-logs-row">
                  <div style={{ minWidth: 0 }}>
                    <div className="form-label" style={{ marginBottom: '2px' }}>
                      Полный сброс и кэш
                    </div>
                    <div className="settings-log-path">
                      Удаляет все задачи, покупки, настройки, токены, прокси, кэш и логи
                    </div>
                  </div>
                  <button
                    type="button"
                    className="btn-danger-outline"
                    onClick={() => setShowClearCacheConfirm(true)}
                    disabled={clearingCache}
                  >
                    <Trash2 size={14} />
                    Очистить кэш
                  </button>
                </div>

                {settingsErrorMsg && (
                  <div className="alert-banner error">
                    <AlertCircle size={16} />
                    <span>{settingsErrorMsg}</span>
                  </div>
                )}

                {settingsSaveMsg && (
                  <div className="alert-banner success">
                    <Check size={16} />
                    <span>{settingsSaveMsg}</span>
                  </div>
                )}
              </div>

              <div className="modal-footer" style={{ justifyContent: 'space-between' }}>
                <span className="settings-version-tag">
                  AvitoAutoBuy v{appVersion}{gitHash ? ` (${gitHash})` : ''}
                </span>
                <div style={{ display: 'flex', gap: '8px' }}>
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
              <button className="modal-close-btn" onClick={() => setShowScheduleModal(false)}>
                <X size={20} />
              </button>
            </div>

            <form onSubmit={handleScheduleSubmit}>
              <div className="modal-body">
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
                      Для планирования автозакупки необходимо указать данные получателя (ФИО, телефон, почта) и способ
                      выбора ПВЗ (пункт на карте или адрес доставки).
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
                        {settings.pvzMode === 'auto' ? (
                          <>
                            <strong>Авто-ПВЗ ({CRITERION_LABELS[settings.pvzCriterion] || 'Лучшая цена'}):</strong>{' '}
                            {settings.deliveryAddress?.addressText}
                          </>
                        ) : (
                          <>
                            <strong>ПВЗ:</strong> {settings.pickupPoint?.address}
                          </>
                        )}
                      </div>
                      <div style={{ color: 'var(--text-secondary)', marginTop: '2px' }}>
                        <strong>Получатель:</strong> {settings.recipient?.name} ({settings.recipient?.phone}) ·{' '}
                        <strong>Оплата:</strong> Авито Кошелёк
                      </div>
                    </div>
                    <div style={{ display: 'flex', gap: '6px' }}>
                      {settings.pvzMode === 'auto' ? (
                        <button
                          type="button"
                          className="btn-secondary"
                          style={{
                            padding: '4px 8px',
                            fontSize: '11px',
                            display: 'flex',
                            alignItems: 'center',
                            gap: '4px'
                          }}
                          onClick={() => {
                            setShowScheduleModal(false);
                            openAddressPage(false);
                          }}
                        >
                          <Navigation size={12} />
                          Адрес
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn-secondary"
                          style={{
                            padding: '4px 8px',
                            fontSize: '11px',
                            display: 'flex',
                            alignItems: 'center',
                            gap: '4px'
                          }}
                          onClick={() => setShowPvzMapModal(true)}
                        >
                          <MapPin size={12} />
                          Карта
                        </button>
                      )}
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
                        setCheckedItem(null);
                      }}
                      required
                    />
                    <button
                      type="button"
                      className="btn-secondary"
                      onClick={() => handleCheckItem()}
                      disabled={checkingUrl || !itemUrl}
                    >
                      {checkingUrl ? <RefreshCw size={14} className="spin" /> : 'Проверить'}
                    </button>
                  </div>
                </div>

                {itemCheckError && (
                  <div className="alert-banner error">
                    <ShieldAlert size={16} />
                    <span>{itemCheckError}</span>
                  </div>
                )}

                {checkedItem && (
                  <div className="item-preview-card">
                    <ItemImage
                      key={checkedItem.image || checkedItem.url}
                      src={checkedItem.image}
                      alt="Preview"
                      className="preview-thumb"
                    />
                    <div className="preview-details">
                      <div className="preview-title">{checkedItem.title}</div>
                      <div className="preview-price">{checkedItem.priceText}</div>
                      {checkedItem.noStock ? (
                        <div style={{ fontSize: '12px', color: '#e3b341', marginTop: '4px' }}>
                          ⚠️ Товара сейчас нет в наличии — задачу можно создать, в момент старта будет дожим до 10 сек.
                        </div>
                      ) : (
                        <div style={{ fontSize: '12px', color: 'var(--status-payment)', marginTop: '4px' }}>
                          ✓ Авито Доставка поддерживается
                        </div>
                      )}
                    </div>
                  </div>
                )}

                <div className="form-group">
                  <label className="form-label">Дата и время автозакупки (с секундами)</label>
                  <input
                    type="datetime-local"
                    step="1"
                    className="form-input"
                    value={scheduledAt}
                    onChange={(e) => setScheduledAt(e.target.value)}
                    required
                  />
                  <span style={{ fontSize: '12px', color: 'var(--text-muted)' }}>
                    За 8 секунд до старта приложение прогреет TLS-соединение, а в заданную секунду начнёт оформление.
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
                    onChange={(e) => setEditingTask({ ...editingTask, url: e.target.value })}
                    required
                  />
                </div>

                <div className="form-group">
                  <label className="form-label">Дата и время закупки (с секундами)</label>
                  <input
                    type="datetime-local"
                    step="1"
                    className="form-input"
                    value={editingTask.scheduledAt || ''}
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

      {/* Modal: Login */}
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
                При нажатии на кнопку откроется отдельное окно Авито без сессии. Войдите в аккаунт — после успешного
                входа окно закроется автоматически.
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

      {/* Modal: PVZ Map */}
      {showPvzMapModal && (
        <PvzYandexMapModal
          initialAddress={settings.pickupPoint?.address}
          initialPickupPoint={settings.pickupPoint}
          onSelectPvz={(point) => {
            const nextSettings = {
              ...settings,
              pvzMode: 'manual',
              pickupPoint: {
                address: point.address,
                provider: point.provider || 'pochta',
                terminalNumber: point.terminalNumber || '',
                ...(typeof point.lat === 'number' && typeof point.lon === 'number'
                  ? { lat: point.lat, lon: point.lon }
                  : {})
              }
            };
            setSettings(nextSettings);
            setShowPvzMapModal(false);
            if (!showSettingsModal) {
              saveSettings(nextSettings)
                .then((res) => setSettingsValid(!!res?.isValid))
                .catch((err) => console.error('Failed to persist PVZ from schedule modal:', err));
            }
          }}
          onClose={() => setShowPvzMapModal(false)}
        />
      )}

      {/* Modal: Session Expired */}
      {sessionExpiredMessage && (
        <div className="modal-overlay" style={{ zIndex: 1100 }}>
          <div className="modal-content" style={{ maxWidth: '420px' }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <AlertTriangle size={18} color="#f85149" />
                Сессия устарела
              </h2>
            </div>
            <div className="modal-body">
              <p style={{ margin: 0, fontSize: '14px', lineHeight: 1.5, color: 'var(--text-primary)' }}>
                {sessionExpiredMessage}
              </p>
            </div>
            <div className="modal-footer">
              <button
                type="button"
                className="btn-primary"
                onClick={() => setSessionExpiredMessage('')}
              >
                Ок
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Confirm Full Wipe & Cache Clear */}
      {showClearCacheConfirm && (
        <div className="modal-overlay" style={{ zIndex: 1150 }}>
          <div className="modal-content" style={{ maxWidth: '460px' }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <AlertTriangle size={18} color="#f85149" />
                Подтверждение очистки данных
              </h2>
              {!clearingCache && (
                <button
                  type="button"
                  className="modal-close-btn"
                  onClick={() => setShowClearCacheConfirm(false)}
                >
                  <X size={18} />
                </button>
              )}
            </div>
            <div className="modal-body" style={{ gap: '12px' }}>
              <p style={{ margin: 0, fontSize: '14px', lineHeight: 1.5, color: 'var(--text-primary)' }}>
                Вы действительно хотите очистить кэш и сбросить приложение? Будут <strong>безвозвратно удалены</strong> все данные:
              </p>
              <ul style={{ margin: 0, paddingLeft: '20px', fontSize: '13px', lineHeight: 1.6, color: 'var(--text-secondary)' }}>
                <li>все запланированные и купленные товары (включая историю заказов);</li>
                <li>настройки получателя, адреса доставки и выбранный ПВЗ;</li>
                <li>авторизация в аккаунте Авито (потребуется повторный вход);</li>
                <li>список прокси-серверов, режим прокси и результаты проверки;</li>
                <li>кэш браузера, карты ПВЗ и все файлы логов работы приложения.</li>
              </ul>
            </div>
            <div className="modal-footer">
              <button
                type="button"
                className="btn-secondary"
                onClick={() => setShowClearCacheConfirm(false)}
                disabled={clearingCache}
              >
                Отмена
              </button>
              <button
                type="button"
                className="btn-danger"
                onClick={handleClearCache}
                disabled={clearingCache}
                style={{ padding: '9px 16px', fontWeight: 600 }}
              >
                {clearingCache ? (
                  <>
                    <RefreshCw size={14} className="spin" />
                    Удаление...
                  </>
                ) : (
                  <>
                    <Trash2 size={14} />
                    Удалить всё
                  </>
                )}
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Mandatory Restart After Cache Clear (non-dismissible) */}
      {showRestartModal && (
        <div className="modal-overlay" style={{ zIndex: 1200 }}>
          <div className="modal-content" style={{ maxWidth: '430px' }} onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h2 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <RefreshCw size={18} color="#58a6ff" />
                Требуется перезапуск
              </h2>
            </div>
            <div className="modal-body">
              <p style={{ margin: 0, fontSize: '14px', lineHeight: 1.5, color: 'var(--text-primary)' }}>
                Все данные, настройки, задачи, логи и кэш приложения успешно удалены. Для продолжения работы необходимо перезапустить приложение.
              </p>
            </div>
            <div className="modal-footer">
              <button
                type="button"
                className="btn-primary"
                onClick={handleRestartApp}
                disabled={restartingApp}
              >
                {restartingApp ? (
                  <>
                    <RefreshCw size={15} className="spin" />
                    Перезапуск...
                  </>
                ) : (
                  'Перезапустить приложение'
                )}
              </button>
            </div>
          </div>
        </div>
      )}
      {confirmLogout && <MessageDialog title="Выйти из аккаунта?"
        message="Вы действительно хотите выйти из аккаунта Авито?"
        confirmLabel="Выйти" pendingLabel="Выход…" pending={loggingOut}
        onClose={() => setConfirmLogout(false)} onConfirm={handleLogout} />}
      {deleteTaskTarget && <MessageDialog title="Удалить покупку?"
        message="Вы действительно хотите удалить эту запланированную покупку?"
        onClose={() => setDeleteTaskTarget(null)} onConfirm={handleConfirmDeleteTask} pending={deletingTask} />}
      {messages.length > 0 && <MessageDialog key={messages[0].id}
        message={messages[0].text} onClose={() => setMessages((current) => current.slice(1))} />}
    </div>
  );
}
