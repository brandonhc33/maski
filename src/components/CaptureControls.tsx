import { FlipHorizontal2, Pause, Play, RefreshCw, Square } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";

const VEADOTUBE = "veadotube";

export function CaptureControls({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { camera, options, updateCamera, updateOptions } = profiles;
  const { physicalCameras, models, controlsLocked, formatsBusy, formatsError, resolutionOptions, frameRateOptions, selectedPixelFormats, previewActive, operationBusy, devicesBusy, engine } = runtime;
  const avatar = engine.source === "veadotube";
  const originLocked = operationBusy || runtime.sourceSwitching || runtime.modelSwitching || engine.state === "starting" || engine.state === "stopping";
  // Elegir una webcam la usa como fuente aunque su perfil guarde veadotube.
  function changeOrigin(value: string) {
    if (value === VEADOTUBE) return void runtime.changeSource("veadotube");
    const profileApplied = value !== camera.cameraPath && profiles.changeCamera(value, models, "camera");
    if (!profileApplied && avatar) void runtime.changeSource("camera");
  }
  return <section className="capture-controls" aria-label="Origen y captura">
    <div className="capture-fields">
      <label>Origen
        <select value={avatar ? VEADOTUBE : camera.cameraPath} onChange={(event) => changeOrigin(event.target.value)} disabled={originLocked}
          title="Una webcam con el recorte del modelo o el avatar de veadotube. En marcha cambia en vivo entre la webcam en uso y veadotube sin cortar la cámara virtual.">
          {!physicalCameras.length && <option value="" disabled>No se encontraron cámaras</option>}
          {/* En marcha no se cambia de webcam: sólo entre la actual y veadotube. */}
          {physicalCameras.map((device) => <option key={device.path} value={device.path} disabled={previewActive && device.path !== camera.cameraPath}>{device.name} · {device.path}</option>)}
          <option value={VEADOTUBE}>veadotube</option>
        </select>
      </label>
      <button className="field-refresh" onClick={() => void runtime.refreshDevices(true)} disabled={devicesBusy} title="Actualizar cámaras" aria-label="Actualizar cámaras">
        <RefreshCw size={14} className={devicesBusy ? "spin" : ""} />
      </button>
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
      <button type="button" className={options.mirrorComposition ? "mirror-button active" : "mirror-button"}
        onClick={() => updateOptions({ mirrorComposition: !options.mirrorComposition })} aria-pressed={options.mirrorComposition}
        title="Invertir toda la imagen publicada, incluido el fondo de espera">
        <FlipHorizontal2 size={15} /><span><strong>Espejar composición</strong></span><b>{options.mirrorComposition ? "Sí" : "No"}</b>
      </button>
    </div>
    <div className="capture-summary">
      {avatar ? <span className="field-help">Con veadotube, resolución y FPS son los de la salida.</span>
        : <span className={formatsError ? "field-error" : "field-help"} title={formatsError}>
          {formatsBusy ? "Consultando formatos V4L2…" : formatsError || (selectedPixelFormats.length ? `Formatos: ${selectedPixelFormats.join(" / ")}` : "Selecciona un modo de captura.")}
        </span>}
      <button className={`secondary-button pause-button ${runtime.engine.standby ? "resume" : "pause"}`} onClick={() => void runtime.toggleStandby()}
        disabled={!previewActive || operationBusy || runtime.modelSwitching} aria-pressed={runtime.engine.standby}
        title="Muestra el fondo de espera y mantiene la cámara virtual activa">
        {runtime.engine.standby ? <Play size={15} /> : <Pause size={15} />}
        {runtime.engine.standby ? "Reanudar cámara" : "Pausar cámara"}
      </button>
      <button className={`primary-button ${previewActive ? "danger" : ""}`} onClick={() => void runtime.togglePreview()} disabled={(!previewActive && !camera.cameraPath && runtime.engine.source !== "veadotube") || operationBusy || runtime.modelSwitching || runtime.engine.state === "starting" || runtime.engine.state === "stopping"}>
        {previewActive ? <Square size={16} /> : <Play size={16} />}
        {operationBusy || runtime.modelSwitching || runtime.engine.state === "starting" || runtime.engine.state === "stopping" ? "Espera…" : previewActive ? "Detener cámara" : "Iniciar cámara"}
      </button>
    </div>
  </section>;
}
