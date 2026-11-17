import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

export async function getBootstrap() {
  return invoke('get_bootstrap');
}

export function saveTheme(theme) {
  return invoke('set_theme', { theme });
}

export async function getStatus() {
  return invoke('get_status');
}

export async function openAvitoLogin() {
  return invoke('open_avito_login');
}

export async function closeAvitoLogin() {
  return invoke('close_avito_login');
}

export async function logoutUser() {
  return invoke('logout');
}

export async function verifyAvitoSession() {
  return invoke('verify_avito_session');
}

export async function saveSettings(settings) {
  return invoke('save_settings', { settings });
}

export async function checkItem(url) {
  return invoke('check_item', { url });
}

export async function createTask({ url, scheduledAt, itemInfo }) {
  return invoke('create_task', { url, scheduledAt, itemInfo: itemInfo || null });
}

export async function updateTask({ id, scheduledAt, url }) {
  return invoke('update_task', { id, scheduledAt, url });
}

export async function deleteTask(id) {
  return invoke('delete_task', { id });
}

export async function runTaskNow(id) {
  return invoke('run_task_now', { id });
}

export async function reorderTask(id, targetId) {
  return invoke('reorder_task', { id, targetId });
}

export async function recheckQueuePayment(id) {
  return invoke('recheck_queue_payment', { id });
}

export async function getProxyStats() {
  return invoke('get_proxy_stats');
}

export async function refreshProxies() {
  return invoke('refresh_proxies');
}

export async function updateProxyConfig(mode, customProxies) {
  return invoke('update_proxy_config', { mode, customProxies });
}

export async function fetchPvzPoints(lat, lon, spanLat, spanLon) {
  return invoke('fetch_pvz_points', { lat, lon, spanLat, spanLon });
}

export async function fetchPvzInfo(ids) {
  return invoke('fetch_pvz_info', { ids });
}

export async function geocode(q) {
  return invoke('geocode', { q });
}

export async function reverseGeocode(lat, lon) {
  return invoke('reverse_geocode', { lat, lon });
}

export async function listAvitoAddresses() {
  return invoke('list_avito_addresses');
}

export async function setDefaultAvitoAddress(addressId, geoSessionId = '') {
  return invoke('set_default_avito_address', { addressId, geoSessionId });
}

export async function deleteAvitoAddress(addressId, geoSessionId = '') {
  return invoke('delete_avito_address', { addressId, geoSessionId });
}

export async function openDataDir() {
  return invoke('open_data_dir');
}

export async function openExternalUrl(url) {
  return invoke('open_external_url', { url });
}

export async function clearAppCache() {
  return invoke('clear_app_cache');
}

export async function restartApp() {
  return invoke('restart_app');
}

export function writeClientLog(level, message) {
  return invoke('write_client_log', { level, message }).catch(() => {});
}

export async function subscribeEvents(handlers) {
  const unlisteners = await Promise.all([
    listen('auth-state-changed', (e) => handlers.onAuthState?.(e.payload)),
    listen('session-expired', (e) => handlers.onSessionExpired?.(e.payload)),
    listen('avito-login-opened', () => handlers.onLoginOpened?.()),
    listen('avito-login-closed', () => handlers.onLoginClosed?.()),
    listen('settings-updated', (e) => handlers.onSettingsUpdated?.(e.payload)),
    listen('task-added', (e) => handlers.onTaskAdded?.(e.payload)),
    listen('task-updated', (e) => handlers.onTaskUpdated?.(e.payload)),
    listen('task-deleted', (e) => handlers.onTaskDeleted?.(e.payload)),
    listen('task-log', (e) => handlers.onTaskLog?.(e.payload)),
    listen('tasks-reordered', (e) => handlers.onTasksReordered?.(e.payload)),
    listen('proxy-stats-updated', (e) => handlers.onProxyStats?.(e.payload))
  ]);

  return () => {
    unlisteners.forEach((fn) => fn());
  };
}
