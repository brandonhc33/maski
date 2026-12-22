import { Camera, CircleAlert, RefreshCw } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import { useLasting } from "../hooks/useLasting";
import { onAir } from "../lib/status";

const badges = { live: "En vivo", paused: "En pausa", off: "Apagada" };

export function Preview({ runtime, optionsError }: { runtime: EngineController; optionsError: string }) {
  const { previewImageRef, previewActive, engine, operationBusy, previewError, system } = runtime;
  const state = onAir(engine);
  const connecting = useLasting(operationBusy || engine.state === "starting");
  return <section className={`preview-stage is-${state}`} aria-label="Vista previa">
    <img ref={previewImageRef} className={previewActive ? "effect-preview is-active" : "effect-preview"} alt="Vista previa procesada" />
    {!previewActive && <div className="preview-placeholder"><Camera size={64} strokeWidth={1.2} /><strong>Tu cámara, tu fondo</strong><span>Enciéndela para ver cómo te verán los demás.</span></div>}
    <div className="preview-badge">{badges[state]}</div>
    {connecting && <div className="preview-connecting"><RefreshCw className="spin" size={20} />{previewActive ? "Actualizando cámara…" : "Conectando cámara…"}</div>}
    {optionsError || previewError || engine.state === "error" ? <div role="alert" className="preview-message is-error"><CircleAlert size={18} />{optionsError || previewError || engine.message}</div>
      : !system.modelAvailable && engine.source !== "veadotube" && <div className="preview-message"><CircleAlert size={18} />Sin modelo cargado. Descarga uno desde Recorte para activar los efectos.</div>}
  </section>;
}
