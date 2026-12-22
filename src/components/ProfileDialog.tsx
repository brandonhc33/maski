import { useEffect, useId, useRef, useState, type FormEvent } from "react";
import { createPortal } from "react-dom";
import { Trash2, X } from "lucide-react";

/** Las que Maski reconoce y se ofrecen siempre; el id es el nombre en minúsculas. */
const commonApps = ["Chrome", "Firefox", "Zen", "Discord", "Zoom", "OBS"];

type Props = { mode: "create" | "edit"; initialName: string; initialApps: string[]; /** La que usa la cámara ahora, aunque no sea de las habituales. */ currentApp?: string | null; /** Si es el perfil de inicio, y cómo se llama el que lo es ahora. */ initialStartup: boolean; startupName?: string; onSave: (name: string, apps: string[], startup: boolean) => Promise<boolean>; onDelete?: () => Promise<boolean>; onClose: () => void; error: string; saving: boolean };

export function ProfileDialog({ mode, initialName, initialApps, currentApp, initialStartup, startupName, onSave, onDelete, onClose, error, saving }: Props) {
  const id = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const [name, setName] = useState(initialName);
  const [apps, setApps] = useState(initialApps);
  const [startup, setStartup] = useState(initialStartup);
  const [choices] = useState(() => {
    const names = currentApp ? [...commonApps, currentApp] : commonApps;
    const known = new Map(names.map((item) => [item.toLowerCase(), item]));
    for (const app of initialApps) if (!known.has(app)) known.set(app, app);
    return [...known];
  });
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
    const saved = await onSave(name.trim(), apps, startup);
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

  // Fuera de la cabecera para no heredar su región de arrastre.
  return createPortal(<dialog ref={dialogRef} className="profile-dialog" aria-labelledby={`${id}-title`} aria-describedby={`${id}-help`}
    onCancel={(event) => { event.preventDefault(); if (!submitting) onClose(); }}>
    <form onSubmit={(event) => void submit(event)} aria-busy={submitting}>
      <div className="profile-dialog-header">
        <h2 id={`${id}-title`}>{editing ? "Editar perfil" : "Nuevo perfil"}</h2>
        <button type="button" className="icon-button" aria-label={editing ? "Cerrar edición de perfil" : "Cerrar nuevo perfil"} onClick={onClose} disabled={submitting}><X size={18} /></button>
      </div>
      <p id={`${id}-help`}>{editing ? "Cambia el nombre del perfil y cuándo se activa. Los ajustes de cámara y efectos se guardan automáticamente." : "Guarda la configuración actual de esta cámara con un nombre."}</p>
      <label htmlFor={`${id}-name`}>Nombre del perfil
        <input ref={inputRef} id={`${id}-name`} type="text" value={name} onChange={(event) => setName(event.target.value)}
          required maxLength={80} disabled={submitting} aria-invalid={Boolean(visibleError)} aria-describedby={visibleError ? `${id}-error` : undefined} />
      </label>
      <div className="startup-choice">
        <label className="settings-check"><input type="checkbox" checked={startup} disabled={submitting} aria-describedby={`${id}-startup-help`}
          onChange={(event) => setStartup(event.target.checked)} /><span>Abrir Maski siempre con este perfil</span></label>
        <p id={`${id}-startup-help`}>{initialStartup ? "Es el perfil de inicio. Para eliminarlo, marca antes otro."
          : startupName ? `Ahora se abre con «${startupName}».` : "Ahora se abre con el último que usaste."}</p>
      </div>
      <fieldset className="app-choices" disabled={submitting} aria-describedby={`${id}-apps-help`}>
        <legend>Activar este perfil cuando abra la cámara</legend>
        <div>{choices.map(([app, label]) => <label key={app}>
          <input type="checkbox" checked={apps.includes(app)}
            onChange={(event) => setApps(event.target.checked ? [...apps, app] : apps.filter((item) => item !== app))} /><span>{label}</span>
        </label>)}</div>
        <p id={`${id}-apps-help`}>Meet o Teams en el navegador cuentan como el navegador. Cada app activa un solo perfil.</p>
      </fieldset>
      {visibleError && <p id={`${id}-error`} className="field-error" role="alert">{visibleError}</p>}
      <div className="profile-dialog-actions">
        {onDelete && <button type="button" className="danger-button" onClick={() => void remove()} disabled={submitting || saving || initialStartup}
          title={initialStartup ? "Es el perfil de inicio. Marca antes otro." : undefined}><Trash2 size={16} />Eliminar perfil</button>}
        <button type="button" className="secondary-button" onClick={onClose} disabled={submitting}>Cancelar</button>
        <button type="submit" className="primary-button is-off" disabled={submitting || saving || !name.trim()}>{submitting || saving ? "Guardando…" : editing ? "Guardar cambios" : "Crear perfil"}</button>
      </div>
    </form>
  </dialog>, document.body);
}
