import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { Trash2, X } from "lucide-react";

type Props = { mode: "create" | "edit"; initialName: string; onSave: (name: string) => Promise<boolean>; onDelete?: () => Promise<boolean>; onClose: () => void; error: string; saving: boolean };

export function ProfileDialog({ mode, initialName, onSave, onDelete, onClose, error, saving }: Props) {
  const id = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [name, setName] = useState(initialName);
  const [submitting, setSubmitting] = useState(false);
  const [submitted, setSubmitted] = useState(false);
  const visibleError = submitted ? error : "";
  const editing = mode === "edit";

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const previousFocus = document.activeElement;
    // showModal mantiene el foco dentro del diálogo; al cerrar vuelve al control de origen.
    dialog.showModal();
    inputRef.current?.focus();
    inputRef.current?.select();
    return () => {
      dialog.close();
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
    };
  }, []);

  async function submit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (submitting || saving || !name.trim()) return;
    setSubmitted(true);
    setSubmitting(true);
    const saved = await onSave(name.trim());
    setSubmitting(false);
    if (saved) onClose();
  }

  async function remove() {
    if (!onDelete) return;
    setSubmitted(true);
    setSubmitting(true);
    const removed = await onDelete();
    setSubmitting(false);
    if (removed) onClose();
  }

  // Fuera de la cabecera para no heredar su región de arrastre ni user-select.
  return createPortal(<dialog ref={dialogRef} className="profile-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-help`}
    onCancel={(event) => { event.preventDefault(); if (!submitting) onClose(); }}>
    <form onSubmit={(event) => void submit(event)} aria-busy={submitting}>
      <div className="profile-dialog-header">
        <h2 id={`${id}-title`}>{editing ? "Editar perfil" : "Nuevo perfil"}</h2>
        <button type="button" className="icon-button" aria-label={editing ? "Cerrar edición de perfil" : "Cerrar nuevo perfil"} onClick={onClose} disabled={submitting}><X size={18} /></button>
      </div>
      <p id={`${id}-help`}>{editing ? "Cambia el nombre del perfil. Los ajustes de cámara y efectos se guardan automáticamente." : "Guarda la configuración actual de esta cámara con un nombre."}</p>
      <label htmlFor={`${id}-name`}>Nombre del perfil
        <input ref={inputRef} id={`${id}-name`} type="text" value={name} onChange={(event) => setName(event.target.value)}
          required maxLength={80} disabled={submitting} aria-invalid={Boolean(visibleError)} aria-describedby={visibleError ? `${id}-error` : undefined} />
      </label>
      {visibleError && <p id={`${id}-error`} className="field-error" role="alert">{visibleError}</p>}
      <div className="profile-dialog-actions">
        {onDelete && <button type="button" className="danger-button" onClick={() => void remove()} disabled={submitting || saving}><Trash2 size={16} />Eliminar perfil</button>}
        <button type="button" className="secondary-button" onClick={onClose} disabled={submitting}>Cancelar</button>
        <button type="submit" className="primary-button is-off" disabled={submitting || saving || !name.trim()}>{submitting || saving ? "Guardando…" : editing ? "Guardar cambios" : "Crear perfil"}</button>
      </div>
    </form>
  </dialog>, document.body);
}
