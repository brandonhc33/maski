import { useState, type ReactNode } from "react";
import { ChevronDown, Film, FlipHorizontal2, Pin, Plus, RefreshCw, Trash2 } from "lucide-react";
import { MAX_PINNED, type BackgroundsController } from "../hooks/useBackgrounds";
import type { ProfilesController } from "../hooks/useProfiles";
import type { BackgroundLibrary, VideoResolution } from "../lib/types";
import { BackgroundName, nameTitle, SlidingName } from "./BackgroundName";
import { ControlSlider } from "./ControlSlider";

const colors = [
  { hex: "#2f7d6b", name: "Verde" }, { hex: "#3c4a9e", name: "Azul" }, { hex: "#c65a4a", name: "Terracota" },
  { hex: "#e3d9c8", name: "Arena" }, { hex: "#33323b", name: "Grafito" }, { hex: "#000000", name: "Negro" },
];
const sections = [{ id: "background", name: "En vivo" }, { id: "standby", name: "Cuando pausas" }] as const;

export function EffectTile({ name, active, onClick, disabled, children }: { name: string; active: boolean; onClick: () => void; disabled?: boolean; children?: ReactNode }) {
  return <button type="button" className={active ? "background-item active" : "background-item"} aria-pressed={active} onClick={onClick} disabled={disabled}>
    {children}<span className="tile-name">{name}</span>
  </button>;
}

export function BackgroundTab({ profiles, library }: { profiles: ProfilesController; library: BackgroundsController }) {
  const { options, updateOptions } = profiles;
  const { backgroundsLoading, fileInputRef, backgroundImporting, backgroundImportTarget, backgroundProgress, backgroundDeletingId, backgroundError, chooseImport, importBackground, renameBackground, removeBackground, pinned, togglePin } = library;
  const [target, setTarget] = useState<BackgroundLibrary>("background");
  const standby = target === "standby";
  // Cada sección sólo ve su biblioteca: un id de la otra no está aquí.
  const backgrounds = library.backgrounds[target];
  // «transparent» publica negro: se muestra como un color más.
  const color = options.mode === "transparent" ? "#000000" : options.color;
  const colorMode = options.mode === "color" || options.mode === "transparent";
  const usesLibrary = standby || options.mode === "image";
  const selectedId = standby ? options.standbyBackgroundId : options.backgroundId;
  const selected = usesLibrary ? backgrounds.find((background) => background.id === selectedId) : undefined;
  const resolution = standby ? options.standbyVideoResolution : options.videoResolution;
  const mirrored = standby ? options.mirrorStandbyBackground : options.mirrorBackground;
  const [width, height] = profiles.camera.resolution.split("x").map(Number);
  const largest = selected?.kind === "video" ? [...selected.videoVariants].sort((a, b) => b.height - a.height)[0] : undefined;
  const importing = backgroundImporting && backgroundImportTarget === target;

  function currentName(section: BackgroundLibrary) {
    if (section === "background" && options.mode === "blur") return "Desenfoque";
    if (section === "background" && colorMode) return "Color";
    const id = section === "standby" ? options.standbyBackgroundId : options.backgroundId;
    const current = library.backgrounds[section].find((item) => item.id === id);
    return current?.name ?? (section === "standby" && id == null ? "Fondo oscuro" : "Sin elegir");
  }

  return <section className="background-section">
    <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp,image/gif,video/mp4,video/webm,video/quicktime,video/x-matroska" hidden onChange={(event) => void importBackground(event.target.files?.[0])} />
    {sections.map(({ id, name }) => {
      const open = target === id;
      return <div key={id} className={open ? "background-group is-open" : "background-group"}>
        <h2><button type="button" className="group-header" aria-expanded={open} aria-controls={`background-group-${id}`} onClick={() => setTarget(id)}>
          <span>{name}</span>{!open && <small>{currentName(id)}</small>}<ChevronDown size={18} className="chevron" />
        </button></h2>
        {open && <div id={`background-group-${id}`} className="background-settings">
          {standby && <p className="field-help">Se ve al pausar y con la cámara apagada.</p>}
          <div className="background-grid" role="group" aria-label={standby ? "Fondos de espera" : "Fondos"} tabIndex={0}>
            {standby ? <div className="background-tile">
              <EffectTile name="Fondo oscuro" active={selectedId == null} disabled={backgroundsLoading} onClick={() => updateOptions({ standbyBackgroundId: null })}><span className="tile-art art-dark" /></EffectTile>
            </div> : <>
              <EffectTile name="Desenfoque" active={options.mode === "blur"} onClick={() => updateOptions({ mode: "blur" })}><span className="tile-art art-blur" /></EffectTile>
              <EffectTile name="Color" active={colorMode} onClick={() => updateOptions({ mode: "color", color })}><span className="tile-art" style={{ background: color }} /></EffectTile>
            </>}
            <button type="button" className="background-item import-item" onClick={() => chooseImport(target)} disabled={backgroundImporting || backgroundsLoading}
              aria-label={importing ? backgroundProgress : standby ? "Importar fondo de espera" : "Importar imagen o video"}
              title="Importa una imagen, un GIF o un video de hasta 60 s">
              <span className="tile-art">{importing ? <RefreshCw className="spin" size={20} /> : <Plus size={22} />}</span>
              <span className="tile-name">{importing ? backgroundProgress : "Importar"}</span>
            </button>
            {backgrounds.map((background) => {
              const active = usesLibrary && selectedId === background.id;
              const isPinned = !standby && pinned.includes(background.id);
              const pinLabel = `${isPinned ? "Quitar del" : "Fijar en el"} modo mini: ${background.name}`;
              return <div className="background-tile" key={background.id}>
                <button type="button" className={active ? "background-item active" : "background-item"} title={nameTitle(background.name)} aria-pressed={active}
                  onClick={() => updateOptions(standby ? { standbyBackgroundId: background.id } : { mode: "image", backgroundId: background.id })}>
                  <span className="tile-art"><img crossOrigin="anonymous" loading="lazy" decoding="async" src={background.dataUrl} alt="" />
                    {background.kind === "video" && <span className="video-badge" role="img" aria-label={`Video, ${Math.round(background.durationSeconds ?? 0)} segundos`}>
                      <Film size={12} />{Math.floor((background.durationSeconds ?? 0) / 60)}:{String(Math.floor((background.durationSeconds ?? 0) % 60)).padStart(2, "0")}
                    </span>}</span>
                  <SlidingName name={background.name} />
                </button>
                {!standby && (isPinned || pinned.length < MAX_PINNED) && <button type="button" className="pin-button" aria-pressed={isPinned}
                  aria-label={pinLabel} title={pinLabel} onClick={() => togglePin(background.id)}><Pin size={14} /></button>}
              </div>;
            })}
          </div>
          {backgroundsLoading && <small className="field-help" role="status">Cargando biblioteca y preparando miniaturas…</small>}
          {!standby && pinned.length === MAX_PINNED && <small className="field-help">{MAX_PINNED} de {MAX_PINNED} fijados. Quita uno para fijar otro.</small>}
          {!standby && options.mode === "blur" && <div className="selected-background"><ControlSlider label="Cuánto desenfocar" value={options.blurStrength}
            onChange={(blurStrength) => updateOptions({ blurStrength })} /></div>}
          {!standby && colorMode && <div className="selected-background color-swatches" role="group" aria-label="Color del fondo">
            {colors.map(({ hex, name: colorName }) => <button key={hex} type="button" className="swatch" aria-label={colorName} title={colorName} aria-pressed={color === hex}
              style={{ background: hex }} onClick={() => updateOptions({ mode: "color", color: hex })} />)}
            <input type="color" aria-label="Otro color" title="Otro color" value={color} onChange={(event) => updateOptions({ mode: "color", color: event.target.value })} />
          </div>}
          {selected && <div className="selected-background">
            <div className="selected-row">
              <BackgroundName key={selected.id} name={selected.name} onRename={(name) => renameBackground(selected, target, name)} />
              <button type="button" className="icon-button" onClick={() => void removeBackground(selected, target)} disabled={backgroundDeletingId === selected.id}
                title={`Eliminar ${selected.name}`} aria-label={`Eliminar ${selected.name}`}>
                {backgroundDeletingId === selected.id ? <RefreshCw className="spin" size={16} /> : <Trash2 size={16} />}
              </button>
            </div>
            <div className="selected-options">
              {selected.kind === "video" && <label>Calidad del video
                <select value={resolution} title={`Salida actual: ${width}×${height}`} onChange={(event) => {
                  const value = event.target.value as VideoResolution;
                  updateOptions(standby ? { standbyVideoResolution: value } : { videoResolution: value });
                }}>
                  <option value="auto">Automática, según la salida</option><option value="720">720p, menor consumo</option>
                  <option value="1080" disabled={!selected.videoHeights.includes(1080)}>1080p, alta calidad</option>
                  <option value="original">Máxima{largest ? ` · ${largest.width}×${largest.height}` : ", la mejor disponible"}</option>
                </select>
              </label>}
              <button type="button" className="quick-button" aria-label="Voltear fondo" aria-pressed={mirrored}
                onClick={() => updateOptions(standby ? { mirrorStandbyBackground: !mirrored } : { mirrorBackground: !mirrored })}>
                <FlipHorizontal2 size={16} />Voltear</button>
            </div>
          </div>}
          {backgroundError && <p role="alert" className="field-error">{backgroundError}</p>}
        </div>}
      </div>;
    })}
  </section>;
}
