import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";

type Props = { onCreate: (name: string) => Promise<boolean>; onClose: () => void; error: string };

export function CreateProfileDialog({ onCreate, onClose, error }: Props) {
  const id = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [name, setName] = useState("Reunión");
  const [submitting, setSubmitting] = useState(false);
  const [submitted, setSubmitted] = useState(false);
  const visibleError = submitted ? error : "";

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
    if (submitting || !name.trim()) return;
    setSubmitted(true);
    setSubmitting(true);
    const saved = await onCreate(name.trim());
    setSubmitting(false);
    if (saved) onClose();
  }

  // Fuera de la cabecera para no heredar su región de arrastre ni user-select.
  return createPortal(<dialog ref={dialogRef} className="profile-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-help`}
    onCancel={(event) => { event.preventDefault(); if (!submitting) onClose(); }}>
    <form onSubmit={(event) => void submit(event)} aria-busy={submitting}>
      <div className="profile-dialog-header">
        <h2 id={`${id}-title`}>Nuevo perfil</h2>
        <button type="button" className="field-refresh" aria-label="Cerrar nuevo perfil" onClick={onClose} disabled={submitting}><X size={16} /></button>
      </div>
      <p id={`${id}-help`}>Guarda la configuración actual de esta cámara con un nombre.</p>
      <label htmlFor={`${id}-name`}>Nombre del perfil
        <input ref={inputRef} id={`${id}-name`} type="text" value={name} onChange={(event) => setName(event.target.value)}
          required disabled={submitting} aria-invalid={Boolean(visibleError)} aria-describedby={visibleError ? `${id}-error` : undefined} />
      </label>
      {visibleError && <p id={`${id}-error`} className="field-error" role="alert">{visibleError}</p>}
      <div className="profile-dialog-actions">
        <button type="button" className="secondary-button" onClick={onClose} disabled={submitting}>Cancelar</button>
        <button type="submit" className="primary-button" disabled={submitting || !name.trim()}>{submitting ? "Guardando…" : "Crear perfil"}</button>
      </div>
    </form>
  </dialog>, document.body);
}
