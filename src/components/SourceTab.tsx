import { RefreshCw } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import type { CameraBrightnessMode } from "../lib/types";
import { ControlSlider } from "./ControlSlider";
import { ExpressionGrid } from "./ExpressionGrid";
import { Switch } from "./Switch";

const VEADOTUBE = "veadotube";
const brightnessModes: { value: CameraBrightnessMode; label: string; help: string }[] = [
  { value: "camera", label: "Sin cambios", help: "Maski no toca el brillo de la webcam." },
  { value: "manual", label: "Manual", help: "Fija el brillo de la webcam. Vuelve a su valor al apagar la cámara." },
  { value: "auto", label: "Automático, según tu cara", help: "Mide el brillo de la persona y ajusta la webcam cada segundo. Vuelve a su valor al apagar la cámara." },
];

/** El origen (webcam o avatar de veadotube) y las opciones del elegido. */
export function SourceTab({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { camera, options, updateCamera, updateOptions } = profiles;
  const { engine, physicalCameras, models, previewActive, controlsLocked, formatsBusy, formatsError, devicesBusy, resolutionOptions, frameRateOptions } = runtime;
  const brightnessMode = brightnessModes.find((mode) => mode.value === options.cameraBrightnessMode) ?? brightnessModes[0];
  const avatar = engine.source === "veadotube";
  const originLocked = runtime.operationBusy || runtime.sourceSwitching || runtime.modelSwitching || engine.state === "starting" || engine.state === "stopping";
  // Elegir una webcam la usa como fuente aunque su perfil guarde veadotube.
  function chooseCamera(path: string) {
    const profileApplied = path !== camera.cameraPath && profiles.changeCamera(path, models, "camera");
    if (!profileApplied && avatar) void runtime.changeSource("camera");
  }

  return <section className="panel-section">
    <div className="title-row"><h2>Origen</h2>
      <button type="button" className="icon-button" onClick={() => void runtime.refreshDevices(true)} disabled={devicesBusy} title="Buscar cámaras" aria-label="Actualizar cámaras">
        <RefreshCw size={16} className={devicesBusy ? "spin" : ""} />
      </button>
    </div>
    <div className="origin-list" role="group" aria-label="Origen">
      {/* En marcha no se cambia de webcam: sólo entre la actual y veadotube. */}
      {physicalCameras.map((device) => {
        const blocked = previewActive && device.path !== camera.cameraPath;
        return <button key={device.path} type="button" className="choice" data-origin={device.path} aria-pressed={!avatar && device.path === camera.cameraPath}
          disabled={originLocked || blocked} title={blocked ? "Apaga la cámara para cambiar de webcam" : device.path} onClick={() => chooseCamera(device.path)}>
          <strong>{device.name}</strong><small>Webcam</small></button>;
      })}
      {!physicalCameras.length && <div className="choice is-empty"><strong>Sin webcam</strong><small>Conecta una para usarla</small></div>}
      <button type="button" className="choice" data-origin={VEADOTUBE} aria-pressed={avatar} disabled={originLocked}
        onClick={() => { if (!avatar) void runtime.changeSource("veadotube"); }}><strong>veadotube</strong><small>Avatar</small></button>
    </div>
    {avatar ? <>
      <ExpressionGrid runtime={runtime} />
      <Switch label="Voltear sólo el avatar" checked={options.mirrorCamera} onChange={(mirrorCamera) => updateOptions({ mirrorCamera })} help="El fondo queda como está." />
      <details className="technical"><summary>Cómo preparar veadotube</summary>
        <p>Activa su servidor PipeWire, el fondo «transparente» y «limitado a 30», y encuadra allí el avatar. Maski no abre la webcam.</p></details>
    </> : <>
      <ControlSlider label="Brillo" value={options.brightness} min={50} max={150} onChange={(brightness) => updateOptions({ brightness })} />
      <ControlSlider label="Contraste" value={options.contrast} min={50} max={150} onChange={(contrast) => updateOptions({ contrast })} />
      <Switch label="Mantener los FPS con poca luz" checked={options.prioritizeFrameRate} onChange={(prioritizeFrameRate) => updateOptions({ prioritizeFrameRate })}
        help={options.prioritizeFrameRate ? "Imagen fluida, con algo más de ruido." : "Ahora la webcam puede bajar los FPS para aclarar la imagen."} />
      <Switch label="Voltear sólo mi imagen" checked={options.mirrorCamera} onChange={(mirrorCamera) => updateOptions({ mirrorCamera })} help="El fondo queda como está." />
      <label htmlFor="camera-brightness-mode">Luz de la webcam
        <select id="camera-brightness-mode" value={brightnessMode.value} aria-describedby="camera-brightness-help"
          onChange={(event) => updateOptions({ cameraBrightnessMode: event.target.value as CameraBrightnessMode })}>
          {brightnessModes.map((mode) => <option key={mode.value} value={mode.value}>{mode.label}</option>)}
        </select>
        <small id="camera-brightness-help">{brightnessMode.help}</small>
      </label>
      {brightnessMode.value === "manual" && <ControlSlider label="Nivel de luz de la webcam" value={options.cameraBrightness}
        onChange={(cameraBrightness) => updateOptions({ cameraBrightness })} />}
    </>}
    <div className="video-format">
      <label>Resolución
        <select value={camera.resolution} onChange={(event) => updateCamera({ resolution: event.target.value })} disabled={controlsLocked || formatsBusy}>
          {resolutionOptions.map((value) => <option key={value} value={value}>{value.replace("x", "×")}</option>)}
        </select>
      </label>
      <label>FPS
        <select value={camera.fps} onChange={(event) => updateCamera({ fps: event.target.value })} disabled={controlsLocked || formatsBusy}>
          {frameRateOptions.map((fps) => <option key={fps} value={fps}>{fps}</option>)}
        </select>
      </label>
      <small className={formatsError && !avatar ? "field-error" : "field-help"}>{formatsError && !avatar ? formatsError
        : previewActive ? "Apaga la cámara para cambiarlos." : avatar ? "Son los de la imagen que se publica." : "Se aplican al encender la cámara."}</small>
    </div>
  </section>;
}
