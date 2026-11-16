import { useEffect, useId, useRef } from 'react';
import { AlertTriangle, Info, X } from 'lucide-react';

export default function MessageDialog({ message, onClose, title = 'Сообщение', confirmLabel = 'Удалить', pendingLabel = 'Удаление…', onConfirm, pending = false }) {
  const dialogRef = useRef(null);
  const buttonRef = useRef(null);
  const titleId = useId();
  const messageId = useId();

  useEffect(() => {
    const dialog = dialogRef.current;
    dialog.showModal();
    buttonRef.current?.focus();
    return () => dialog.close();
  }, []);

  return (
    <dialog ref={dialogRef} className="message-dialog" role="alertdialog"
      aria-modal="true" aria-labelledby={titleId} aria-describedby={messageId}
      onCancel={(event) => { event.preventDefault(); if (!pending) onClose(); }}>
      <div className="modal-header">
        <h2 className="modal-title message-dialog-title" id={titleId}>
          {onConfirm ? <AlertTriangle size={18} /> : <Info size={18} />}{title}
        </h2>
        <button type="button" className="modal-close-btn" aria-label="Закрыть сообщение" disabled={pending} onClick={onClose}>
          <X size={18} />
        </button>
      </div>
      <div className="modal-body" id={messageId}>{message}</div>
      <div className="modal-footer">
        <button ref={buttonRef} type="button" className={onConfirm ? 'btn-secondary' : 'btn-primary'} disabled={pending} onClick={onClose}>
          {onConfirm ? 'Отмена' : 'Понятно'}
        </button>
        {onConfirm && <button type="button" className="btn-danger" disabled={pending} onClick={onConfirm}>
          {pending ? pendingLabel : confirmLabel}
        </button>}
      </div>
    </dialog>
  );
}
