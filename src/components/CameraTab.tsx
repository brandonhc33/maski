import { Camera, Gauge } from "lucide-react";
import type { ProfilesController } from "../hooks/useProfiles";
import { ControlSlider } from "./ControlSlider";

export function CameraTab({ profiles }: { profiles: ProfilesController }) {
  const { options, updateOptions } = profiles;
  return <section className="panel-section">
    <div className="section-title"><Camera size={18} /><h2>Imagen de la cámara</h2></div>
    <ControlSlider label="Brillo de cámara" value={options.brightness} min={50} max={150} onChange={(brightness) => updateOptions({ brightness })} />
    <ControlSlider label="Contraste de cámara" value={options.contrast} min={50} max={150} onChange={(contrast) => updateOptions({ contrast })} />
    <p className="field-help">Se aplican a la señal de la cámara antes de componer el fondo.</p>
    <button type="button" className={options.prioritizeFrameRate ? "mirror-button active" : "mirror-button"}
      onClick={() => updateOptions({ prioritizeFrameRate: !options.prioritizeFrameRate })} aria-pressed={options.prioritizeFrameRate}
      title="Fija la exposición para que la cámara no baje los FPS con poca luz. La imagen puede verse más oscura: compénsala con el brillo.">
      <Gauge size={17} /><span><strong>Fluidez</strong><small>Prioriza FPS con exposición fija.</small></span><b>{options.prioritizeFrameRate ? "Sí" : "No"}</b>
    </button>
  </section>;
}
