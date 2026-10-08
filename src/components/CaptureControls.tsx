import { FlipHorizontal2, Play, RefreshCw, Square } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";

export function CaptureControls({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { camera, options, updateCamera, updateOptions } = profiles;
  const { physicalCameras, models, controlsLocked, formatsBusy, formatsError, resolutionOptions, frameRateOptions, selectedPixelFormats, previewActive, operationBusy, devicesBusy } = runtime;
  return <section className="capture-controls" aria-label="Captura de cámara">
    <div className="capture-fields">
      <label>Cámara
        <select value={camera.cameraPath} onChange={(event) => profiles.changeCamera(event.target.value, models)} disabled={controlsLocked}>
          {!physicalCameras.length && <option value="">No se encontraron cámaras</option>}
          {physicalCameras.map((device) => <option key={device.path} value={device.path}>{device.name} · {device.path}</option>)}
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
      <button className={options.mirrorCamera ? "mirror-button active" : "mirror-button"} onClick={() => updateOptions({ mirrorCamera: !options.mirrorCamera })} aria-pressed={options.mirrorCamera}>
        <FlipHorizontal2 size={15} /><span><strong>Espejar</strong></span><b>{options.mirrorCamera ? "Sí" : "No"}</b>
      </button>
    </div>
    <div className="capture-summary">
      <span className={formatsError ? "field-error" : "field-help"} title={formatsError}>
        {formatsBusy ? "Consultando formatos V4L2…" : formatsError || (selectedPixelFormats.length ? `Formatos: ${selectedPixelFormats.join(" / ")}` : "Selecciona un modo de captura.")}
      </span>
      <button className={`primary-button ${previewActive ? "danger" : ""}`} onClick={() => void runtime.togglePreview()} disabled={!camera.cameraPath || operationBusy || runtime.modelSwitching || runtime.engine.state === "starting" || runtime.engine.state === "stopping"}>
        {previewActive ? <Square size={16} /> : <Play size={16} />}
        {operationBusy || runtime.modelSwitching || runtime.engine.state === "starting" || runtime.engine.state === "stopping" ? "Espera…" : previewActive ? "Detener cámara" : "Iniciar cámara"}
      </button>
    </div>
  </section>;
}
