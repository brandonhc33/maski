import { Check, ChevronUp, CircleAlert } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import { frameCost, virtualCameraProblem } from "../lib/status";
import type { StageLatencies } from "../lib/types";

const stages: { key: keyof StageLatencies; label: string }[] = [
  { key: "capture", label: "captura" }, { key: "decode", label: "decodificación" }, { key: "preprocess", label: "preproceso" },
  { key: "inference", label: "inferencia" }, { key: "postprocess", label: "posproceso" }, { key: "compose", label: "composición" },
  { key: "convert", label: "conversión" }, { key: "write", label: "escritura" },
];
function formatLatency(latency: StageLatencies, percentile: "p50Ms" | "p95Ms") {
  return stages.map(({ key, label }) => `${label} ${latency[key]?.[percentile].toFixed(1) ?? "—"}`).join(" · ");
}

/** Una frase sobre la salud de Maski; al abrirla, el detalle técnico. */
export function HealthDetails({ runtime }: { runtime: EngineController }) {
  const { system, engine } = runtime;
  const avatar = engine.source === "veadotube";
  const running = engine.state === "running";
  const virtualCamera = virtualCameraProblem(system);
  const problem = virtualCamera?.label ?? (!avatar && !system.modelAvailable ? "Falta el modelo"
    : running && !engine.cameraConnected ? "Sin señal" : "");
  const cost = running ? frameCost(engine.latency) : null;
  return <details className="diagnostics" onToggle={(event) => { if (event.currentTarget.open) void runtime.refreshErrors(); }}>
    <summary className={problem ? "quick-button has-problem" : "quick-button"} title="Ver el estado y las medidas">
      {problem ? <CircleAlert size={18} /> : <Check size={18} />}
      <span>{problem || (running && !engine.resting ? `Todo bien, ${Math.round(engine.fps)} FPS` : "Todo listo")}</span><ChevronUp size={16} className="chevron" />
    </summary>
    <div className="diagnostics-popover">
      {virtualCamera && <div className="diagnostics-fix"><strong>{virtualCamera.title}</strong><p>{virtualCamera.help}</p><code>{runtime.command}</code></div>}
      <dl>
        <dt>Cámara virtual</dt><dd>{virtualCamera ? "No está lista" : "Lista para tus apps"}</dd>
        <dt>Uso</dt><dd>{engine.consumerConnected ? "Una app la está usando" : "Ninguna app la está usando"}</dd>
        <dt>{avatar ? "Avatar" : "Webcam"}</dt><dd>{engine.cameraConnected ? "Recibiendo imagen" : running ? "Sin señal" : "Apagada"}</dd>
        <dt>Procesa con</dt><dd>{system.cudaAvailable ? "Tarjeta gráfica (CUDA)" : "Procesador"}</dd>
        {runtime.actualFormat && <><dt>Formato</dt><dd>{runtime.actualFormat}</dd></>}
      </dl>
      {cost !== null && <p><strong>Unos {Math.round(cost)} ms por cuadro.</strong> A 30 FPS hay 33 ms disponibles.</p>}
      <details className="technical"><summary>Medidas por etapa, en ms</summary>
        <p>Mediana: {formatLatency(engine.latency, "p50Ms")}</p><p>Peor 5 %: {formatLatency(engine.latency, "p95Ms")}</p>
      </details>
      {runtime.recentErrors.length > 0 && <div><strong>Último error</strong><p className="diagnostics-error">{runtime.recentErrors.at(-1)?.message}</p></div>}
      <button type="button" className="secondary-button" disabled={runtime.diagnosticsBusy} onClick={() => void runtime.saveDiagnostics()}>
        {runtime.diagnosticsBusy ? "Exportando…" : "Exportar diagnóstico"}
      </button>
      {runtime.diagnosticsPath && <p role="status">Guardado en {runtime.diagnosticsPath}</p>}
      {runtime.diagnosticsError && <p role="alert" className="field-error">{runtime.diagnosticsError}</p>}
    </div>
  </details>;
}
