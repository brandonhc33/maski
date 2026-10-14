import { Camera, FlipHorizontal2, Gauge, SunMedium } from "lucide-react";
import type { ProfilesController } from "../hooks/useProfiles";
import type { CameraBrightnessMode } from "../lib/types";
import { ControlSlider } from "./ControlSlider";

const brightnessModes: { value: CameraBrightnessMode; label: string; help: string }[] = [
  { value: "camera", label: "Sin cambios", help: "Maski no toca el brillo de la webcam." },
  { value: "manual", label: "Manual", help: "Fija el brillo de la webcam. Se restaura al detener la cámara." },
  { value: "auto", label: "Automático", help: "Mide el brillo de la persona y ajusta la webcam cada segundo, sin alejarse mucho del valor de fábrica. Se restaura al detener la cámara." },
];

export function CameraTab({ profiles }: { profiles: ProfilesController }) {
  const { options, updateOptions } = profiles;
  const brightnessMode = brightnessModes.find((mode) => mode.value === options.cameraBrightnessMode) ?? brightnessModes[0];
  return <section className="panel-section">
    <div className="section-title"><Camera size={18} /><h2>Imagen de la cámara</h2></div>
    <button type="button" className={options.mirrorCamera ? "mirror-button active" : "mirror-button"}
      onClick={() => updateOptions({ mirrorCamera: !options.mirrorCamera })} aria-pressed={options.mirrorCamera}
      title="Invertir horizontalmente la cámara y su recorte">
      <FlipHorizontal2 size={17} /><span><strong>Espejar cámara</strong><small>Invierte la cámara y su recorte.</small></span><b>{options.mirrorCamera ? "Sí" : "No"}</b>
    </button>
    <div className="field-group">
      <label className="field-header" htmlFor="camera-brightness-mode"><span><SunMedium size={13} /> Brillo de la webcam</span></label>
      <select id="camera-brightness-mode" value={brightnessMode.value} aria-describedby="camera-brightness-help"
        onChange={(event) => updateOptions({ cameraBrightnessMode: event.target.value as CameraBrightnessMode })}>
        {brightnessModes.map((mode) => <option key={mode.value} value={mode.value}>{mode.label}</option>)}
      </select>
      <small id="camera-brightness-help" className="field-help">{brightnessMode.help} Ajusta la imagen antes del recorte: también cambia lo que ve el modelo.</small>
    </div>
    {brightnessMode.value === "manual" && <ControlSlider label="Nivel de brillo de la webcam" value={options.cameraBrightness}
      onChange={(cameraBrightness) => updateOptions({ cameraBrightness })} help="Porcentaje del rango que admite la webcam." />}
    <ControlSlider label="Brillo de imagen" value={options.brightness} min={50} max={150} onChange={(brightness) => updateOptions({ brightness })} />
    <ControlSlider label="Contraste de imagen" value={options.contrast} min={50} max={150} onChange={(contrast) => updateOptions({ contrast })} />
    <p className="field-help">Brillo y contraste de imagen se aplican a la señal publicada; no cambian el recorte.</p>
    <button type="button" className={options.prioritizeFrameRate ? "mirror-button active" : "mirror-button"}
      onClick={() => updateOptions({ prioritizeFrameRate: !options.prioritizeFrameRate })} aria-pressed={options.prioritizeFrameRate}
      title="Sí: exposición fija para mantener los FPS con poca luz, con más ruido. No: la webcam elige la exposición; mejor imagen con poca luz, pero puede bajar los FPS.">
      <Gauge size={17} /><span><strong>Fluidez</strong><small>{options.prioritizeFrameRate
        ? "Prioriza FPS con exposición fija."
        : "Exposición automática: mejor imagen, puede bajar los FPS."}</small></span><b>{options.prioritizeFrameRate ? "Sí" : "No"}</b>
    </button>
  </section>;
}
