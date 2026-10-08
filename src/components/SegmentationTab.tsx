import { Cpu, Download, RefreshCw } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import type { SegmentationQuality } from "../lib/types";
import { ControlSlider } from "./ControlSlider";

const qualityOptions: { value: SegmentationQuality; label: string; help: string }[] = [
  { value: "auto", label: "Automática", help: "Usa 640×360 con CUDA y capturas de 640×360 o más; en otro caso, 256×144." },
  { value: "performance", label: "Rendimiento · 256×144", help: "Menor carga; los bordes quedan menos definidos." },
  { value: "detail", label: "Detalle · 640×360", help: "Refina los bordes. En CPU puede no alcanzar 30 máscaras por segundo." },
];

export function SegmentationTab({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { options, updateOptions, camera } = profiles;
  const { models, modelSwitching, modelDownloading, modelError, downloadProgress, downloadableModel, changeModel, downloadAvailableModel } = runtime;
  const activeModel = models.find((model) => model.id === camera.modelId);
  const quality = qualityOptions.find((option) => option.value === options.segmentationQuality) ?? qualityOptions[0];
  const fixedInput = activeModel?.fixedInput;
  return <section className="panel-section">
    <div className="section-title"><Cpu size={18} /><h2>Modelo y recorte</h2></div>
    <div className="field-group model-selector">
      <div className="field-header"><span>Modelo de segmentación</span>
        <span className={modelSwitching ? "model-state switching" : "model-state"}>{modelSwitching ? "Cargando…" : "Cambio en vivo"}</span>
      </div>
      <select aria-label="Modelo de segmentación" value={camera.modelId} onChange={(event) => void changeModel(event.target.value)} disabled={modelSwitching || modelDownloading || runtime.operationBusy || runtime.engine.state === "starting" || runtime.engine.state === "stopping"}>
        {!camera.modelId && <option value="">{models.length ? "Descarga un modelo para comenzar" : "Sin modelos registrados"}</option>}
        {models.map((model) => <option key={model.id} value={model.id} disabled={!model.compatible}>
          {model.name}{!model.compatible ? " · requiere CUDA" : !model.available ? ` · descargar ${(model.sizeBytes / 1024 / 1024).toFixed(1)} MB` : ""}
        </option>)}
      </select>
      <small className="field-help">{activeModel?.unavailableReason ?? activeModel?.recommendedFor ?? "Descarga un modelo compatible para activar los efectos."}</small>
      {modelError && <small role="alert" className="field-error">{modelError}</small>}
      {downloadableModel && <button className="secondary-button model-download" onClick={() => void downloadAvailableModel(downloadableModel)} disabled={modelDownloading || modelSwitching}>
        {modelDownloading ? <RefreshCw className="spin" size={15} /> : <Download size={15} />}
        {modelDownloading ? "Descargando y verificando…" : `Descargar ${downloadableModel.name} · ${(downloadableModel.sizeBytes / 1024 / 1024).toFixed(1)} MB`}
      </button>}
      {modelDownloading && downloadProgress && <div className="download-progress" role="status" aria-live="polite">
        <progress aria-label="Progreso de descarga del modelo" value={downloadProgress.downloadedBytes} max={downloadProgress.totalBytes || 1} />
        <small>{downloadProgress.stage === "verifying" ? "Verificando SHA-256…" : `${Math.min(100, Math.round(downloadProgress.downloadedBytes / Math.max(1, downloadProgress.totalBytes) * 100))} % · ${(downloadProgress.downloadedBytes / 1024 / 1024).toFixed(1)} / ${(downloadProgress.totalBytes / 1024 / 1024).toFixed(1)} MB`}</small>
      </div>}
    </div>
    <div className="field-group">
      <label className="field-header" htmlFor="segmentation-quality"><span>Calidad del recorte</span></label>
      <select id="segmentation-quality" value={quality.value} aria-describedby="segmentation-quality-help" disabled={Boolean(fixedInput)}
        onChange={(event) => updateOptions({ segmentationQuality: event.target.value as SegmentationQuality })}>
        {qualityOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
      <small id="segmentation-quality-help" className="field-help">{fixedInput
        ? `${activeModel?.name} usa siempre ${fixedInput[0]}×${fixedInput[1]}; la calidad sólo cambia los modelos RVM.`
        : quality.help}</small>
    </div>
    <ControlSlider label="Sensibilidad de la persona" value={options.detectionSensitivity} onChange={(detectionSensitivity) => updateOptions({ detectionSensitivity })}
      help="Bájalo si incluye objetos; súbelo si elimina cabello, manos o ropa." />
    <ControlSlider label="Suavizado del borde" value={options.edgeSoftness} onChange={(edgeSoftness) => updateOptions({ edgeSoftness })}
      help="Añade una transición gradual para evitar un corte duro." />
    <ControlSlider label="Suavizado temporal" value={options.temporalSmoothing} onChange={(temporalSmoothing) => updateOptions({ temporalSmoothing })}
      help="Reduce el parpadeo entre frames; valores altos reaccionan más lentamente al movimiento." />
  </section>;
}
