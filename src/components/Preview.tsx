import { Camera, CircleAlert, RefreshCw } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProcessingOptions } from "../lib/types";

export function Preview({ runtime, options, optionsError }: { runtime: EngineController; options: ProcessingOptions; optionsError: string }) {
  const { previewImageRef, previewActive, engine, operationBusy, previewError, system } = runtime;
  return <section className="preview-card" aria-label="Vista previa">
    <div className={`preview-stage ${previewActive && !engine.standby && options.mode === "transparent" ? "show-transparency" : ""}`}>
      <img ref={previewImageRef} className={previewActive ? "effect-preview is-active" : "effect-preview"} alt="Vista previa procesada" />
      {!previewActive && <div className="preview-placeholder"><Camera size={64} strokeWidth={1} /><strong>Tu cámara, tu fondo</strong><span>Inicia la cámara para ver el resultado.</span></div>}
      <div className="preview-badge"><span className={previewActive ? (engine.standby ? "standby-dot" : "live-dot") : "idle-dot"} />{previewActive ? (engine.standby ? "EN ESPERA · SEÑAL ACTIVA" : "EFECTOS NATIVOS ACTIVOS") : "VISTA PREVIA"}</div>
      {(operationBusy || engine.state === "starting") && <div className="preview-connecting"><RefreshCw className="spin" size={22} />{previewActive ? "Actualizando cámara…" : "Conectando cámara…"}</div>}
      {optionsError || previewError || engine.state === "error" ? <div role="alert" className="preview-message is-error"><CircleAlert size={18} />{optionsError || previewError || engine.message}</div>
        : !system.modelAvailable && engine.source !== "veadotube" && <div className="preview-message"><CircleAlert size={18} />Sin modelo cargado. Descarga uno desde Recorte para activar los efectos.</div>}
    </div>
    <div className="preview-toolbar">
      <strong title={engine.message}>{engine.message}</strong>
      <span title={previewActive ? "Puedes cerrar esta ventana; Maski seguirá activo desde el tray." : undefined}>
        {runtime.actualFormat || (engine.backend === "NoopSegmenter" ? "Sin modelo cargado" : engine.backend)}
      </span>
    </div>
  </section>;
}
