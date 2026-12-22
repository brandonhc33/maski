import { useState } from "react";
import { ChevronDown, Download, RefreshCw } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import type { SegmentationQuality } from "../lib/types";
import { ControlSlider } from "./ControlSlider";

const qualityOptions: { value: SegmentationQuality; label: string; help: string }[] = [
  { value: "auto", label: "Automática", help: "Usa 640×360 con CUDA y capturas de 640×360 o más; en otro caso, 256×144." },
  { value: "performance", label: "Rendimiento · 256×144", help: "Menor carga; los bordes quedan menos definidos." },
  { value: "detail", label: "Detalle · 640×360", help: "Refina los bordes. En CPU puede no alcanzar 30 máscaras por segundo." },
];

// Cada síntoma mueve los tres ajustes finos a la vez.
const presets = [
  { name: "Se ve bien", help: "Ajuste equilibrado", detectionSensitivity: 65, edgeSoftness: 40, temporalSmoothing: 65 },
  { name: "Me borra el pelo o las manos", help: "Reconoce más de tu silueta", detectionSensitivity: 85, edgeSoftness: 45, temporalSmoothing: 65 },
  { name: "Aparecen cosas del fondo", help: "Recorta con más exigencia", detectionSensitivity: 45, edgeSoftness: 35, temporalSmoothing: 65 },
  { name: "El borde parpadea", help: "Suaviza los cambios entre cuadros", detectionSensitivity: 65, edgeSoftness: 50, temporalSmoothing: 85 },
];

export function SegmentationTab({ profiles, runtime }: { profiles: ProfilesController; runtime: EngineController }) {
  const { options, updateOptions, camera } = profiles;
  const { models, modelSwitching, modelDownloading, modelError, downloadProgress, downloadableModel, changeModel, downloadAvailableModel } = runtime;
  const activeModel = models.find((model) => model.id === camera.modelId);
  const quality = qualityOptions.find((option) => option.value === options.segmentationQuality) ?? qualityOptions[0];
  const fixedInput = activeModel?.fixedInput;
  const [fineOpen, setFineOpen] = useState(false);
  return <section className="panel-section">
    <div className="section-title"><h2>¿Cómo se ve tu contorno?</h2><p className="field-help">Elige lo que te pasa y Maski mueve los ajustes por ti.</p></div>
    <div className="choice-list" role="group" aria-label="Ajuste del contorno">
      {presets.map(({ name, help, ...values }) => <button key={name} type="button" className="choice" onClick={() => updateOptions(values)}
        aria-pressed={options.detectionSensitivity === values.detectionSensitivity && options.edgeSoftness === values.edgeSoftness && options.temporalSmoothing === values.temporalSmoothing}>
        <strong>{name}</strong><small>{help}</small></button>)}
    </div>
    <button type="button" className="disclosure" aria-expanded={fineOpen} aria-controls="fine-tuning" onClick={() => setFineOpen(!fineOpen)}>Ajuste fino<ChevronDown size={18} className="chevron" /></button>
    {fineOpen && <div id="fine-tuning" className="fine-tuning">
      <ControlSlider label="Reconocer a la persona" value={options.detectionSensitivity} onChange={(detectionSensitivity) => updateOptions({ detectionSensitivity })}
        help="Bájalo si incluye objetos; súbelo si borra pelo, manos o ropa." />
      <ControlSlider label="Suavidad del borde" value={options.edgeSoftness} onChange={(edgeSoftness) => updateOptions({ edgeSoftness })}
        help="Evita que el contorno parezca cortado con tijera." />
      <ControlSlider label="Estabilidad" value={options.temporalSmoothing} onChange={(temporalSmoothing) => updateOptions({ temporalSmoothing })}
        help="Reduce el parpadeo; con valores altos sigue más lento tus movimientos." />
      <label htmlFor="segmentation-quality">Calidad del recorte
        <select id="segmentation-quality" value={quality.value} aria-describedby="segmentation-quality-help" disabled={Boolean(fixedInput)}
          onChange={(event) => updateOptions({ segmentationQuality: event.target.value as SegmentationQuality })}>
          {qualityOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
        </select>
        <small id="segmentation-quality-help">{fixedInput ? `${activeModel?.name} usa siempre ${fixedInput[0]}×${fixedInput[1]}; la calidad sólo cambia los modelos RVM.` : quality.help}</small>
      </label>
    </div>}
    <div className="model-selector">
      <label>Modelo
        <select value={camera.modelId} onChange={(event) => void changeModel(event.target.value)} disabled={modelSwitching || modelDownloading || runtime.operationBusy || runtime.engine.state === "starting" || runtime.engine.state === "stopping"}>
          {!camera.modelId && <option value="">{models.length ? "Descarga un modelo para comenzar" : "Sin modelos registrados"}</option>}
          {models.map((model) => <option key={model.id} value={model.id} disabled={!model.compatible}>
            {model.name}{!model.compatible ? " · requiere CUDA" : !model.available ? ` · descargar ${(model.sizeBytes / 1024 / 1024).toFixed(1)} MB` : ""}
          </option>)}
        </select>
      </label>
      <small className="field-help">{modelSwitching ? "Cargando el modelo…" : activeModel?.unavailableReason ?? activeModel?.recommendedFor ?? "Descarga un modelo compatible para activar los efectos."}</small>
      {modelError && <small role="alert" className="field-error">{modelError}</small>}
      {downloadableModel && <button className="secondary-button model-download" onClick={() => void downloadAvailableModel(downloadableModel)} disabled={modelDownloading || modelSwitching}>
        {modelDownloading ? <RefreshCw className="spin" size={16} /> : <Download size={16} />}
        {modelDownloading ? "Descargando y verificando…" : `Descargar ${downloadableModel.name} · ${(downloadableModel.sizeBytes / 1024 / 1024).toFixed(1)} MB`}
      </button>}
      {modelDownloading && downloadProgress && <div className="download-progress" role="status" aria-live="polite">
        <progress aria-label="Progreso de descarga del modelo" value={downloadProgress.downloadedBytes} max={downloadProgress.totalBytes || 1} />
        <small>{downloadProgress.stage === "verifying" ? "Verificando SHA-256…" : `${Math.min(100, Math.round(downloadProgress.downloadedBytes / Math.max(1, downloadProgress.totalBytes) * 100))} % · ${(downloadProgress.downloadedBytes / 1024 / 1024).toFixed(1)} / ${(downloadProgress.totalBytes / 1024 / 1024).toFixed(1)} MB`}</small>
      </div>}
    </div>
  </section>;
}
