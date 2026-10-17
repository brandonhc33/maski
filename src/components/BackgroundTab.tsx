import { useRef, useState, type KeyboardEvent } from "react";
import { Film, FlipHorizontal2, ImagePlus, RefreshCw, Trash2, WandSparkles } from "lucide-react";
import type { BackgroundsController } from "../hooks/useBackgrounds";
import type { ProfilesController } from "../hooks/useProfiles";
import type { BackgroundLibrary, ProcessingOptions, VideoResolution } from "../lib/types";
import { ControlSlider } from "./ControlSlider";

const modes: { id: ProcessingOptions["mode"]; name: string }[] = [
  { id: "transparent", name: "Recorte" }, { id: "blur", name: "Desenfoque" }, { id: "color", name: "Color" }, { id: "image", name: "Imagen" },
];
const targets = [{ id: "background", name: "Habitual" }, { id: "standby", name: "En espera" }] as const;
export function BackgroundTab({ profiles, library }: { profiles: ProfilesController; library: BackgroundsController }) {
  const { options, updateOptions } = profiles;
  const { backgroundsLoading, fileInputRef, backgroundImporting, backgroundImportTarget, backgroundProgress, backgroundDeletingId, backgroundError, chooseImport, importBackground, removeBackground } = library;
  const [target, setTarget] = useState<BackgroundLibrary>("background");
  const tabRefs = useRef<(HTMLButtonElement | null)[]>([]);
  const standby = target === "standby";
  // Cada pestaña sólo ve su biblioteca: un id de la otra no está aquí.
  const backgrounds = library.backgrounds[target];
  const selectedId = standby ? options.standbyBackgroundId : options.backgroundId;
  const selected = backgrounds.find((background) => background.id === selectedId);
  const resolution = standby ? options.standbyVideoResolution : options.videoResolution;
  const mirrored = standby ? options.mirrorStandbyBackground : options.mirrorBackground;
  const mirrorDisabled = standby ? !selected : options.mode !== "image";
  const [width, height] = profiles.camera.resolution.split("x").map(Number);
  const largest = selected?.kind === "video" ? [...selected.videoVariants].sort((a, b) => b.height - a.height)[0] : undefined;
  const showLibrary = standby || options.mode === "image";
  function selectBackground(id: string | null) {
    updateOptions(standby ? { standbyBackgroundId: id } : { backgroundId: id });
  }
  function onTabKey(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let next: number;
    if (event.key === "ArrowRight" || event.key === "ArrowLeft") next = 1 - index;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = 1;
    else return;
    event.preventDefault();
    setTarget(targets[next].id);
    tabRefs.current[next]?.focus();
  }
  return <section className="panel-section background-section">
    <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp,image/gif,video/mp4,video/webm,video/quicktime,video/x-matroska" hidden onChange={(event) => void importBackground(event.target.files?.[0])} />
    <div className="section-title"><WandSparkles size={18} /><h2>Fondo</h2></div>
    <div className="background-tabs" role="tablist" aria-label="Destino del fondo">
      {targets.map((tab, index) => <button key={tab.id} type="button" role="tab" id={`background-tab-${tab.id}`}
        aria-selected={target === tab.id} aria-controls="background-settings-panel" tabIndex={target === tab.id ? 0 : -1}
        ref={(element) => { tabRefs.current[index] = element; }} onClick={() => setTarget(tab.id)} onKeyDown={(event) => onTabKey(event, index)}>{tab.name}</button>)}
    </div>
    <div id="background-settings-panel" className="background-settings" role="tabpanel" aria-labelledby={`background-tab-${target}`}>
      {standby ? <p className="background-help">El fondo de espera reemplaza tu imagen al pausar. La cámara virtual sigue activa.</p> : <>
        <div className="mode-grid">
          {modes.map((mode) => <button key={mode.id} className={options.mode === mode.id ? "mode active" : "mode"}
            aria-pressed={options.mode === mode.id} onClick={() => updateOptions({ mode: mode.id })}>
            <span className={`mode-preview ${mode.id}`} />{mode.name}
          </button>)}
        </div>
        {options.mode === "color" && <label>Color del fondo
          <input className="color-picker" type="color" value={options.color} onChange={(event) => updateOptions({ color: event.target.value })} />
        </label>}
        {options.mode === "blur" && <ControlSlider label="Intensidad del desenfoque" value={options.blurStrength}
          onChange={(blurStrength) => updateOptions({ blurStrength })} help="Controla únicamente el fondo; la persona permanece nítida." />}
      </>}
      <button type="button" className={mirrored ? "mirror-button active" : "mirror-button"}
        onClick={() => updateOptions(standby ? { mirrorStandbyBackground: !mirrored } : { mirrorBackground: !mirrored })} disabled={mirrorDisabled}
        aria-pressed={mirrored} title={standby ? (mirrorDisabled ? "Selecciona una imagen o video de espera" : "Invertir el fondo de espera") : (mirrorDisabled ? "Disponible al seleccionar Imagen" : "Invertir el fondo importado")}>
        <FlipHorizontal2 size={17} /><span><strong>Espejar fondo</strong><small>{standby ? "Invierte sólo el fondo de espera." : "Invierte sólo el fondo importado."}</small></span><b>{mirrored ? "Sí" : "No"}</b>
      </button>
      {showLibrary && <div className="background-library">
        {selected?.kind === "video" && <label>Calidad del video
          <select value={resolution} onChange={(event) => {
            const value = event.target.value as VideoResolution;
            updateOptions(standby ? { standbyVideoResolution: value } : { videoResolution: value });
          }}>
            <option value="auto">Automática · según la salida</option><option value="720">720p · menor consumo</option>
            <option value="1080" disabled={!selected.videoHeights.includes(1080)}>1080p · alta calidad</option>
            <option value="original">Máxima{largest ? ` · ${largest.width}×${largest.height}` : " · mejor disponible"}</option>
          </select>
          <small className="field-help">Salida actual: {width}×{height}. Puedes cambiarla antes de iniciar la cámara.</small>
        </label>}
        <button className="secondary-button" onClick={() => chooseImport(target)} disabled={backgroundImporting || backgroundsLoading}>
          {backgroundImporting ? <RefreshCw className="spin" size={15} /> : <ImagePlus size={15} />}
          {backgroundImporting && backgroundImportTarget === target ? backgroundProgress : standby ? "Importar fondo de espera" : "Importar imagen o video"}
        </button>
        {(standby || backgrounds.length > 0) && <div className="background-grid" aria-label={standby ? "Biblioteca de fondos de espera" : "Biblioteca de fondos"} tabIndex={0}>
          {standby && <div className="background-tile">
            <button className={`background-item default-background ${selectedId == null ? "active" : ""}`}
              onClick={() => selectBackground(null)} disabled={backgroundsLoading} aria-pressed={selectedId == null}>
              Fondo oscuro
            </button>
          </div>}
          {backgrounds.map((background) => <div className="background-tile" key={background.id}>
            <button className={selectedId === background.id ? "background-item active" : "background-item"}
              onClick={() => selectBackground(background.id)} title={background.name} aria-pressed={selectedId === background.id}>
              <img crossOrigin="anonymous" loading="lazy" decoding="async" src={background.dataUrl} alt={background.name} />
              {background.kind === "video" && <span className="video-badge" aria-label={`Video, ${Math.round(background.durationSeconds ?? 0)} segundos`}>
                <Film size={12} />{Math.floor((background.durationSeconds ?? 0) / 60)}:{String(Math.floor((background.durationSeconds ?? 0) % 60)).padStart(2, "0")}
              </span>}
            </button>
            <button className="background-delete" onClick={() => void removeBackground(background, target)} disabled={backgroundDeletingId === background.id}
              title={`Eliminar ${background.name}`} aria-label={`Eliminar ${background.name}`}>
              {backgroundDeletingId === background.id ? <RefreshCw className="spin" size={12} /> : <Trash2 size={12} />}
            </button>
          </div>)}
        </div>}
        {backgrounds.length === 0 && <small className="empty-library" role={backgroundsLoading ? "status" : undefined}>
          {backgroundsLoading ? "Cargando biblioteca y preparando miniaturas…" : "Importa una imagen o video; Maski guardará una copia interna."}</small>}
      </div>}
    </div>
    {backgroundError && <p role="alert" className="field-error">{backgroundError}</p>}
  </section>;
}
