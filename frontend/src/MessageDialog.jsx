import { useEffect, useId, useRef } from 'react';
import { Info, X } from 'lucide-react';

export default function MessageDialog({ message, onClose }) {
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
      onCancel={(event) => { event.preventDefault(); onClose(); }}>
      <div className="modal-header">
        <h2 className="modal-title message-dialog-title" id={titleId}>
          <Info size={18} />Сообщение
        </h2>
        <button type="button" className="modal-close-btn" aria-label="Закрыть сообщение" onClick={onClose}>
          <X size={18} />
        </button>
      </div>
      <div className="modal-body" id={messageId}>{message}</div>
      <div className="modal-footer">
        <button ref={buttonRef} type="button" className="btn-primary" onClick={onClose}>Понятно</button>
      </div>
    </dialog>
  );
}
