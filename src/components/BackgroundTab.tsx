import { Film, FlipHorizontal2, ImagePlus, RefreshCw, Trash2, WandSparkles } from "lucide-react";
import type { BackgroundsController } from "../hooks/useBackgrounds";
import type { ProfilesController } from "../hooks/useProfiles";
import type { ProcessingOptions, VideoResolution } from "../lib/types";
import { ControlSlider } from "./ControlSlider";

const modes: { id: ProcessingOptions["mode"]; name: string }[] = [
  { id: "transparent", name: "Recorte" }, { id: "blur", name: "Desenfoque" }, { id: "color", name: "Color" }, { id: "image", name: "Imagen" },
];
export function BackgroundTab({ profiles, library }: { profiles: ProfilesController; library: BackgroundsController }) {
  const { options, updateOptions } = profiles;
  const { backgrounds, backgroundsLoading, fileInputRef, backgroundImporting, backgroundProgress, backgroundDeletingId, backgroundError, importBackground, removeBackground } = library;
  const selected = backgrounds.find((background) => background.id === options.backgroundId);
  return <section className="panel-section">
    <div className="section-title"><WandSparkles size={18} /><h2>Fondo</h2></div>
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
    <button type="button" className={options.mirrorBackground ? "mirror-button active" : "mirror-button"}
      onClick={() => updateOptions({ mirrorBackground: !options.mirrorBackground })} disabled={options.mode !== "image"}
      aria-pressed={options.mirrorBackground} title={options.mode === "image" ? "Invertir el fondo importado" : "Disponible al seleccionar Imagen"}>
      <FlipHorizontal2 size={17} /><span><strong>Espejar fondo</strong><small>Invierte sólo el fondo importado.</small></span><b>{options.mirrorBackground ? "Sí" : "No"}</b>
    </button>
    {options.mode === "image" && <div className="background-library">
      <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp,image/gif,video/mp4,video/webm,video/quicktime,video/x-matroska" hidden onChange={(event) => void importBackground(event.target.files?.[0])} />
      <button className="secondary-button" onClick={() => fileInputRef.current?.click()} disabled={backgroundImporting || backgroundsLoading}>
        {backgroundImporting ? <RefreshCw className="spin" size={15} /> : <ImagePlus size={15} />}{backgroundImporting ? backgroundProgress : "Importar imagen o video"}
      </button>
      {selected?.kind === "video" && <label>Resolución del video
        <select value={options.videoResolution} onChange={(event) => updateOptions({ videoResolution: event.target.value as VideoResolution })}>
          <option value="auto">Automática</option><option value="720">1280×720</option>
          <option value="1080" disabled={!selected.videoHeights.includes(1080)}>1920×1080</option>
        </select>
      </label>}
      {backgrounds.length > 0 ? <div className="background-grid" aria-label="Biblioteca de fondos" tabIndex={0}>
        {backgrounds.map((background) => <div className="background-tile" key={background.id}>
          <button className={options.backgroundId === background.id ? "background-item active" : "background-item"}
            onClick={() => updateOptions({ backgroundId: background.id })} title={background.name} aria-pressed={options.backgroundId === background.id}>
            {/* WebKitGTK exige CORS explícito para cargar asset:// desde Vite. */}
            <img crossOrigin="anonymous" loading="lazy" decoding="async" src={background.dataUrl} alt={background.name} />
            {background.kind === "video" && <span className="video-badge" aria-label={`Video, ${Math.round(background.durationSeconds ?? 0)} segundos`}>
              <Film size={12} />{Math.floor((background.durationSeconds ?? 0) / 60)}:{String(Math.floor((background.durationSeconds ?? 0) % 60)).padStart(2, "0")}
            </span>}
          </button>
          <button className="background-delete" onClick={() => void removeBackground(background)} disabled={backgroundDeletingId === background.id}
            title={`Eliminar ${background.name}`} aria-label={`Eliminar ${background.name}`}>
            {backgroundDeletingId === background.id ? <RefreshCw className="spin" size={12} /> : <Trash2 size={12} />}
          </button>
        </div>)}
      </div> : <small className="empty-library" role={backgroundsLoading ? "status" : undefined}>
        {backgroundsLoading ? "Cargando biblioteca y preparando miniaturas…" : "Importa una imagen o video; Maski guardará una copia interna."}</small>}
    </div>}
    {backgroundError && <p role="alert" className="field-error">{backgroundError}</p>}
  </section>;
}
