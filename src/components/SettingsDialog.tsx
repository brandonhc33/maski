import { useEffect, useId, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { X } from "lucide-react";
import { errorMessage, getAutostart, setAutostart } from "../lib/api";
import type { AutostartStatus } from "../lib/types";

type Props = { onClose: () => void };

/** Configuración de Maski: abrirlo al iniciar sesión, en la bandeja. */
export function SettingsDialog({ onClose }: Props) {
  const id = useId();
  const dialogRef = useRef<HTMLDialogElement>(null);
  const [autostart, setAutostartStatus] = useState<AutostartStatus | null>(null);
  // Lo elegido mientras se escribe o se borra el archivo.
  const [pending, setPending] = useState<boolean | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) return;
    const previousFocus = document.activeElement;
    // showModal mantiene el foco dentro del diálogo; al cerrar vuelve al control de origen.
    dialog.showModal();
    return () => {
      dialog.close();
      if (previousFocus instanceof HTMLElement && previousFocus.isConnected) previousFocus.focus();
    };
  }, []);

  useEffect(() => {
    let cancelled = false;
    getAutostart().then((status) => { if (!cancelled) setAutostartStatus(status); },
      (reason: unknown) => { if (!cancelled) setError(errorMessage(reason, "No se pudo leer el inicio de sesión.")); });
    return () => { cancelled = true; };
  }, []);

  // Si falla, la casilla vuelve a lo que dice el archivo.
  async function changeAutostart(enabled: boolean) {
    setPending(enabled);
    setError("");
    try {
      setAutostartStatus(await setAutostart(enabled));
    } catch (reason) {
      setError(errorMessage(reason, enabled ? "No se pudo activar el inicio de sesión." : "No se pudo desactivar el inicio de sesión."));
    } finally {
      setPending(null);
    }
  }

  const loading = !autostart && !error;
  // Fuera de la cabecera para no heredar su región de arrastre ni user-select.
  return createPortal(<dialog ref={dialogRef} className="profile-dialog settings-dialog" aria-labelledby={`${id}-title`}
    onCancel={(event) => { event.preventDefault(); onClose(); }}>
    <div className="settings-dialog-body" aria-busy={pending !== null || loading}>
      <div className="profile-dialog-header">
        <h2 id={`${id}-title`}>Configuración</h2>
        <button type="button" className="field-refresh" aria-label="Cerrar configuración" onClick={onClose}><X size={16} /></button>
      </div>
      <label className="settings-check">
        <input type="checkbox" checked={pending ?? autostart?.enabled ?? false} disabled={pending !== null || loading}
          onChange={(event) => void changeAutostart(event.target.checked)} aria-describedby={`${id}-autostart-help`} />
        <span>Abrir Maski al iniciar sesión, en la bandeja</span>
      </label>
      <p id={`${id}-autostart-help`}>
        Así la cámara virtual está disponible antes de abrir Chrome, Zen, Discord o Zoom. La ventana no se muestra: ábrela desde la bandeja.
        {autostart && <> Se guarda en <code>{autostart.path}</code>.</>}
      </p>
      {autostart?.otherExecutable && <p className="settings-note" role="status">
        Ahora abre otro ejecutable: <code>{autostart.otherExecutable}</code>. Desactívala y vuelve a activarla para usar este.
      </p>}
      {error && <p className="field-error" role="alert">{error}</p>}
      <div className="profile-dialog-actions">
        <button type="button" className="secondary-button" onClick={onClose}>Cerrar</button>
      </div>
    </div>
  </dialog>, document.body);
}
