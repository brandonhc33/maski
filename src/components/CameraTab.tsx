import { Camera, FlipHorizontal2, Gauge, SunMedium, Webcam } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import type { CameraBrightnessMode, SourceKind } from "../lib/types";
import { ControlSlider } from "./ControlSlider";
import { ExpressionGrid } from "./ExpressionGrid";

const brightnessModes: { value: CameraBrightnessMode; label: string; help: string }[] = [
  { value: "camera", label: "Sin cambios", help: "Maski no toca el brillo de la webcam." },
  { value: "manual", label: "Manual", help: "Fija el brillo de la webcam. Se restaura al detener la cámara." },
  { value: "auto", label: "Automático", help: "Mide el brillo de la persona y ajusta la webcam cada segundo, sin alejarse mucho del valor de fábrica. Se restaura al detener la cámara." },
];

const sources: { value: SourceKind; label: string; help: string }[] = [
  { value: "camera", label: "Cámara", help: "La webcam con el recorte del modelo." },
  { value: "veadotube", label: "veadotube", help: "El avatar de veadotube por PipeWire, sin abrir la webcam. En veadotube activa el servidor PipeWire, el fondo «transparente» y «limitado a 30», y encuadra allí el avatar." },
];

export function CameraTab({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { options, updateOptions } = profiles;
  const { engine } = runtime;
  const brightnessMode = brightnessModes.find((mode) => mode.value === options.cameraBrightnessMode) ?? brightnessModes[0];
  const source = sources.find((item) => item.value === engine.source) ?? sources[0];
  const avatar = source.value === "veadotube";
  const sourceLocked = runtime.operationBusy || runtime.sourceSwitching || runtime.modelSwitching || engine.state === "starting" || engine.state === "stopping";
  return <section className="panel-section">
    <div className="section-title"><Webcam size={18} /><h2>Fuente</h2></div>
    <div className="field-group">
      <label className="field-header" htmlFor="video-source"><span>Origen del video</span></label>
      <select id="video-source" value={source.value} aria-describedby="video-source-help" disabled={sourceLocked}
        onChange={(event) => void runtime.changeSource(event.target.value as SourceKind)}>
        {sources.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}
      </select>
      <small id="video-source-help" className="field-help">{source.help}{engine.state === "running" ? " Cambia en vivo sin cortar la cámara virtual." : ""}</small>
      {avatar && engine.state === "running" && <small role="status" className="field-help">{engine.message}</small>}
    </div>
    {avatar && <ExpressionGrid runtime={runtime} />}
    <div className="section-title"><Camera size={18} /><h2>Imagen de la cámara</h2></div>
    <button type="button" className={options.mirrorCamera ? "mirror-button active" : "mirror-button"}
      onClick={() => updateOptions({ mirrorCamera: !options.mirrorCamera })} aria-pressed={options.mirrorCamera}
      title={avatar ? "Invertir horizontalmente el avatar" : "Invertir horizontalmente la cámara y su recorte"}>
      <FlipHorizontal2 size={17} /><span><strong>Espejar cámara</strong><small>{avatar ? "Invierte el avatar de veadotube." : "Invierte la cámara y su recorte."}</small></span><b>{options.mirrorCamera ? "Sí" : "No"}</b>
    </button>
    {avatar && <p className="field-help">Con veadotube no se usan el brillo de la webcam, el brillo y contraste de imagen ni Fluidez.</p>}
    <div className="field-group">
      <label className="field-header" htmlFor="camera-brightness-mode"><span><SunMedium size={13} /> Brillo de la webcam</span></label>
      <select id="camera-brightness-mode" value={brightnessMode.value} aria-describedby="camera-brightness-help" disabled={avatar}
        onChange={(event) => updateOptions({ cameraBrightnessMode: event.target.value as CameraBrightnessMode })}>
        {brightnessModes.map((mode) => <option key={mode.value} value={mode.value}>{mode.label}</option>)}
      </select>
      <small id="camera-brightness-help" className="field-help">{brightnessMode.help} Ajusta la imagen antes del recorte: también cambia lo que ve el modelo.</small>
    </div>
    {brightnessMode.value === "manual" && <ControlSlider label="Nivel de brillo de la webcam" value={options.cameraBrightness} disabled={avatar}
      onChange={(cameraBrightness) => updateOptions({ cameraBrightness })} help="Porcentaje del rango que admite la webcam." />}
    <ControlSlider label="Brillo de imagen" value={options.brightness} min={50} max={150} disabled={avatar} onChange={(brightness) => updateOptions({ brightness })} />
    <ControlSlider label="Contraste de imagen" value={options.contrast} min={50} max={150} disabled={avatar} onChange={(contrast) => updateOptions({ contrast })} />
    <p className="field-help">Brillo y contraste de imagen se aplican a la señal publicada; no cambian el recorte.</p>
    <button type="button" className={options.prioritizeFrameRate ? "mirror-button active" : "mirror-button"} disabled={avatar}
      onClick={() => updateOptions({ prioritizeFrameRate: !options.prioritizeFrameRate })} aria-pressed={options.prioritizeFrameRate}
      title="Sí: exposición fija para mantener los FPS con poca luz, con más ruido. No: la webcam elige la exposición; mejor imagen con poca luz, pero puede bajar los FPS.">
      <Gauge size={17} /><span><strong>Fluidez</strong><small>{options.prioritizeFrameRate
        ? "Prioriza FPS con exposición fija."
        : "Exposición automática: mejor imagen, puede bajar los FPS."}</small></span><b>{options.prioritizeFrameRate ? "Sí" : "No"}</b>
    </button>
  </section>;
}
