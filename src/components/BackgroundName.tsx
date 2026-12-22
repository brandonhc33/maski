import { useState, type CSSProperties, type FormEvent, type KeyboardEvent } from "react";
import { Check, Pencil, RefreshCw, X } from "lucide-react";

/** Con el movimiento reducido el nombre no se desliza: lo enseña el globo del sistema. */
const still = window.matchMedia("(prefers-reduced-motion: reduce)");
export const nameTitle = (name: string) => still.matches ? name : undefined;

/** Nombre bajo una miniatura. Si no cabe, se desliza al pasar el ratón. */
export function SlidingName({ name }: { name: string }) {
  // Más tiempo cuanto más largo, para poder leerlo.
  const style = { "--slide": `${Math.max(3, name.length * .12)}s` } as CSSProperties;
  return <span className="tile-name is-sliding" style={style}><span>{name}</span></span>;
}

/** Nombre completo del fondo elegido, con el lápiz para cambiarlo. */
export function BackgroundName({ name, onRename }: { name: string; onRename: (name: string) => Promise<boolean> }) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  // Al cerrar el campo el foco vuelve al lápiz.
  const [edited, setEdited] = useState(false);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const next = draft?.trim();
    if (!next || saving) return;
    if (next === name) { setDraft(null); return; }
    setSaving(true);
    const renamed = await onRename(next);
    setSaving(false);
    if (renamed) setDraft(null);
  }
  function onKeyDown(event: KeyboardEvent) {
    if (event.key === "Escape") setDraft(null);
  }

  if (draft === null) return <>
    <strong>{name}</strong>
    <button type="button" className="icon-button" title="Cambiar el nombre" aria-label={`Cambiar el nombre de ${name}`} autoFocus={edited}
      onClick={() => { setEdited(true); setDraft(name); }}><Pencil size={16} /></button>
  </>;
  return <form className="background-rename" onSubmit={(event) => void submit(event)} onKeyDown={onKeyDown}>
    <input type="text" aria-label="Nombre del fondo" value={draft} maxLength={80} autoFocus onFocus={(event) => event.target.select()} onChange={(event) => setDraft(event.target.value)} />
    <button type="submit" className="icon-button" title="Guardar el nombre" aria-label="Guardar el nombre" disabled={!draft.trim()}>{saving ? <RefreshCw className="spin" size={16} /> : <Check size={18} />}</button>
    <button type="button" className="icon-button" title="Dejarlo como estaba" aria-label="Cancelar el cambio de nombre" onClick={() => setDraft(null)}><X size={18} /></button>
  </form>;
}
