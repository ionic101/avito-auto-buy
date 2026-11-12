import React, { useState, useEffect } from 'react';
import {
  ArrowLeft,
  MapPin,
  RefreshCw,
  AlertCircle,
  ExternalLink,
  Info,
  X
} from 'lucide-react';
import {
  listAvitoAddresses,
  setDefaultAvitoAddress,
  deleteAvitoAddress,
  openExternalUrl
} from './api';

export default function AddressSettingsPage({
  authenticated,
  selectedAddress,
  onSelectAddress,
  onAddressDeleted,
  onOpenLogin,
  onBack
}) {
  const [addresses, setAddresses] = useState([]);
  const [geoSessionId, setGeoSessionId] = useState('');
  const [loadingList, setLoadingList] = useState(false);
  const [listError, setListError] = useState('');

  const [selectingId, setSelectingId] = useState(null);
  const [selectErrorMsg, setSelectErrorMsg] = useState('');

  // Delete confirmation + progress + error inside a single modal
  const [deleteTarget, setDeleteTarget] = useState(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState('');

  async function refreshList() {
    if (!authenticated) {
      setAddresses([]);
      setListError('Для загрузки и выбора адресов войдите в аккаунт Авито.');
      return null;
    }
    setLoadingList(true);
    setListError('');
    try {
      const res = await listAvitoAddresses();
      const nextList = res.list || [];
      setAddresses(nextList);
      setGeoSessionId(res.geoSessionId || '');
      if (
        !selectedAddress?.id &&
        !selectedAddress?.addressText?.trim() &&
        nextList.length > 0
      ) {
        const defaultItem = nextList.find((a) => a.isDefault) || nextList[0];
        if (defaultItem) {
          await onSelectAddress({
            id: defaultItem.id,
            addressText: defaultItem.fullText
          });
        }
      }
      return nextList;
    } catch (err) {
      setListError(typeof err === 'string' ? err : err?.message || 'Не удалось загрузить адреса Авито');
      return null;
    } finally {
      setLoadingList(false);
    }
  }

  useEffect(() => {
    if (!authenticated) return;
    let active = true;
    listAvitoAddresses()
      .then((res) => {
        if (!active) return;
        const nextList = res.list || [];
        setAddresses(nextList);
        setGeoSessionId(res.geoSessionId || '');
        setListError('');
        if (
          !selectedAddress?.id &&
          !selectedAddress?.addressText?.trim() &&
          nextList.length > 0
        ) {
          const defaultItem = nextList.find((a) => a.isDefault) || nextList[0];
          if (defaultItem) {
            onSelectAddress({
              id: defaultItem.id,
              addressText: defaultItem.fullText
            });
          }
        }
      })
      .catch((err) => {
        if (!active) return;
        setListError(typeof err === 'string' ? err : err?.message || 'Не удалось загрузить адреса Авито');
      });
    return () => {
      active = false;
    };
  }, [authenticated]);
  async function handleSelectAddress(item) {
    if (selectingId !== null) return;
    setSelectingId(item.id);
    setSelectErrorMsg('');
    try {
      await setDefaultAvitoAddress(item.id, geoSessionId);
      await refreshList();
      await onSelectAddress({
        id: item.id,
        addressText: item.fullText
      });
    } catch (err) {
      const msg =
        typeof err === 'string'
          ? err
          : err?.message || 'Не удалось выбрать адрес доставки в Авито';
      setSelectErrorMsg(msg);
    } finally {
      setSelectingId(null);
    }
  }

  function openDeleteConfirm(item) {
    setDeleteTarget(item);
    setDeleting(false);
    setDeleteError('');
  }

  function closeDeleteModal() {
    if (deleting) return;
    setDeleteTarget(null);
    setDeleteError('');
  }

  async function handleConfirmDelete() {
    if (!deleteTarget || deleting) return;
    setDeleting(true);
    setDeleteError('');
    try {
      const deletedId = deleteTarget.id;
      await deleteAvitoAddress(deletedId, geoSessionId);
      const updatedList = await refreshList();
      if (onAddressDeleted) {
        await onAddressDeleted(deletedId, updatedList || []);
      }
      setDeleting(false);
      setDeleteTarget(null);
    } catch (err) {
      const msg =
        typeof err === 'string'
          ? err
          : err?.message || 'Не удалось удалить адрес в Авито';
      setDeleteError(msg);
      setDeleting(false);
    }
  }

  async function handleBack() {
    if (
      !selectedAddress?.id &&
      !selectedAddress?.addressText?.trim() &&
      addresses.length > 0
    ) {
      const defaultItem = addresses.find((a) => a.isDefault) || addresses[0];
      if (defaultItem) {
        await onSelectAddress({
          id: defaultItem.id,
          addressText: defaultItem.fullText
        });
      }
    }
    onBack();
  }

  return (
    <div className="address-page">
      <div className="address-page-header">
        <button type="button" className="btn-secondary" onClick={handleBack}>
          <ArrowLeft size={16} />
          Назад к настройкам
        </button>
        <div>
          <h1 className="page-title" style={{ fontSize: '20px' }}>
            Адрес доставки для автовыбора ПВЗ
          </h1>
          <p className="page-stats">
            Выбор адреса синхронизируется с адресом доставки по умолчанию в вашем профиле Авито
          </p>
        </div>
      </div>

      {!authenticated && (
        <div className="alert-banner warning" style={{ justifyContent: 'space-between' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
            <AlertCircle size={16} />
            <span>Войдите в аккаунт Авито, чтобы загружать и выбирать адреса доставки.</span>
          </div>
          <button type="button" className="btn-primary" onClick={onOpenLogin}>
            Войти в Авито
          </button>
        </div>
      )}

      <div className="address-hint-banner">
        <div className="address-hint-text">
          <Info size={16} />
          <span>
            Если хотите добавить новый адрес, перейдите в профиль Авито, вкладка <strong>«Адреса»</strong>, создайте там
            адрес и нажмите «Обновить».
          </span>
        </div>
        <button
          type="button"
          className="btn-secondary"
          onClick={() => openExternalUrl('https://www.avito.ru/profile/address').catch(() => {})}
        >
          <ExternalLink size={14} />
          Открыть «Адреса» на Авито
        </button>
      </div>

      <section className="address-panel">
        <div className="address-panel-head">
          <h2
            className="settings-section-title"
            style={{ marginBottom: 0, borderBottom: 'none', paddingBottom: 0 }}
          >
            <MapPin size={16} />
            Сохранённые адреса Авито
          </h2>
          <button
            type="button"
            className="btn-secondary"
            onClick={refreshList}
            disabled={loadingList || !authenticated}
          >
            <RefreshCw size={14} className={loadingList ? 'spin' : ''} />
            Обновить
          </button>
        </div>

        {listError && (
          <div className="alert-banner error">
            <AlertCircle size={16} />
            <span>{listError}</span>
          </div>
        )}

        {addresses.length === 0 && !loadingList && !listError ? (
          <div className="address-empty">
            Список адресов пуст. Добавьте адрес в профиле Авито (вкладка «Адреса») и нажмите «Обновить».
          </div>
        ) : (
          <div className="address-list">
            {addresses.map((item) => {
              const isSelected =
                selectedAddress?.id === item.id ||
                (!selectedAddress?.id && item.isDefault);
              const isSelecting = selectingId === item.id;

              return (
                <div
                  key={item.id}
                  className={`address-item-card ${isSelected ? 'selected' : ''}`}
                >
                  <div className="address-item-title">{item.fullText}</div>

                  <div className="address-item-actions">
                    <button
                      type="button"
                      className={isSelected ? 'btn-address-selected' : 'btn-primary'}
                      disabled={isSelecting || selectingId !== null}
                      onClick={() => handleSelectAddress(item)}
                    >
                      {isSelecting ? 'Выбирается...' : isSelected ? 'Выбрано' : 'Выбрать'}
                    </button>
                    <button
                      type="button"
                      className="btn-danger"
                      disabled={selectingId !== null || deleting}
                      onClick={() => openDeleteConfirm(item)}
                    >
                      Удалить
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {/* Modal: Error on address selection */}
      {selectErrorMsg && (
        <div className="modal-overlay" onClick={() => setSelectErrorMsg('')}>
          <div className="modal-content modal-content-sm" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title" style={{ display: 'flex', alignItems: 'center', gap: '8px' }}>
                <AlertCircle size={18} style={{ color: 'var(--status-error)' }} />
                Не удалось выбрать адрес
              </h3>
              <button className="modal-close-btn" onClick={() => setSelectErrorMsg('')}>
                <X size={20} />
              </button>
            </div>
            <div className="modal-body">
              <div className="alert-banner error">
                <AlertCircle size={16} />
                <span>{selectErrorMsg}</span>
              </div>
            </div>
            <div className="modal-footer">
              <button type="button" className="btn-primary" onClick={() => setSelectErrorMsg('')}>
                Понятно
              </button>
            </div>
          </div>
        </div>
      )}

      {/* Modal: Delete confirmation -> "Удаляем адрес..." -> Error or auto-close */}
      {deleteTarget && (
        <div className="modal-overlay" onClick={closeDeleteModal}>
          <div className="modal-content modal-content-sm" onClick={(e) => e.stopPropagation()}>
            <div className="modal-header">
              <h3 className="modal-title">Удаление адреса</h3>
              {!deleting && (
                <button className="modal-close-btn" onClick={closeDeleteModal}>
                  <X size={20} />
                </button>
              )}
            </div>

            <div className="modal-body">
              {deleting ? (
                <div className="address-deleting-state">
                  <RefreshCw size={22} className="spin" />
                  <span>Удаляем адрес...</span>
                </div>
              ) : deleteError ? (
                <div className="alert-banner error">
                  <AlertCircle size={16} />
                  <span>{deleteError}</span>
                </div>
              ) : (
                <p style={{ fontSize: '14px', color: 'var(--text-primary)', lineHeight: 1.5 }}>
                  Вы действительно хотите удалить адрес <strong>«{deleteTarget.fullText}»</strong> из вашего аккаунта
                  Авито?
                </p>
              )}
            </div>

            {!deleting && (
              <div className="modal-footer">
                {deleteError ? (
                  <button type="button" className="btn-primary" onClick={closeDeleteModal}>
                    Закрыть
                  </button>
                ) : (
                  <>
                    <button type="button" className="btn-secondary" onClick={closeDeleteModal}>
                      Отмена
                    </button>
                    <button type="button" className="btn-danger" onClick={handleConfirmDelete}>
                      Удалить
                    </button>
                  </>
                )}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
