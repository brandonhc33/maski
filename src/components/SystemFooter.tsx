import { StatusPill } from "./StatusPill";
import type { EngineController } from "../hooks/useEngine";
import type { StageLatencies } from "../lib/types";

const stages: { key: keyof StageLatencies; label: string }[] = [
  { key: "capture", label: "captura" }, { key: "decode", label: "decodificación" }, { key: "preprocess", label: "preproceso" },
  { key: "inference", label: "inferencia" }, { key: "postprocess", label: "posproceso" }, { key: "compose", label: "composición" },
  { key: "convert", label: "conversión" }, { key: "write", label: "escritura" },
];
function formatLatency(latency: StageLatencies, percentile: "p50Ms" | "p95Ms") {
  return stages.map(({ key, label }) => `${label}: ${latency[key]?.[percentile].toFixed(1) ?? "—"}`).join(" · ");
}
// Maski sólo publica en «Maski Virtual Camera»; los navegadores necesitan exclusive_caps=1.
function virtualCameraProblem(system: EngineController["system"]) {
  if (!system.v4l2loopbackLoaded) return { label: "Sin loopback", title: "Preparar cámara virtual", help: "Carga v4l2loopback para publicar «Maski Virtual Camera»." };
  if (!system.virtualCameraDevice) return { label: "Sin cámara virtual", title: "Preparar cámara virtual",
    help: "v4l2loopback está cargado sin «Maski Virtual Camera». Recargarlo elimina también sus otras cámaras virtuales (por ejemplo, la de OBS)." };
  if (system.virtualCameraExclusiveCaps === false) return { label: "Sin exclusive_caps", title: "Activar exclusive_caps",
    help: `${system.virtualCameraDevice} no usa exclusive_caps=1: Chrome, Meet y Discord no la mostrarán. Cierra las aplicaciones que la usen y recarga el módulo.` };
  return null;
}
export function SystemFooter({ runtime }: { runtime: EngineController }) {
  const { system, engine } = runtime;
  const virtualCamera = virtualCameraProblem(system);
  return <footer className="system-footer" aria-label="Estado del sistema">
    <div className="system-footer-statuses">
      <StatusPill active={system.cudaAvailable} activeLabel="CUDA" inactiveLabel="CPU" />
      <StatusPill active={!virtualCamera} activeLabel="Loopback" inactiveLabel={virtualCamera?.label ?? ""} />
      <StatusPill active={system.modelAvailable} activeLabel="Modelo" inactiveLabel="Sin modelo" />
      {engine.source === "veadotube"
        ? <StatusPill active={engine.cameraConnected} activeLabel="veadotube" inactiveLabel={engine.state === "running" ? "Sin señal" : "Sin veadotube"} />
        : <StatusPill active={engine.cameraConnected} activeLabel="Webcam" inactiveLabel={engine.state === "running" ? "Reconectando" : "Sin webcam"} />}
      <StatusPill active={engine.consumerConnected} activeLabel="Consumidor" inactiveLabel="Sin consumidor" />
    </div>
    <details className="diagnostics" onToggle={(event) => { if (event.currentTarget.open) void runtime.refreshErrors(); }}>
      <summary title="Ver latencias por etapa y comando de cámara virtual">{engine.fps || 0} FPS · IA p50 {engine.latency.inference?.p50Ms.toFixed(1) ?? "—"} ms</summary>
      <div className="diagnostics-popover">
        <strong>Latencias por etapa (ms)</strong>
        <p>p50 · {formatLatency(engine.latency, "p50Ms")}</p><p>p95 · {formatLatency(engine.latency, "p95Ms")}</p>
        {runtime.recentErrors.length > 0 && <><strong>Último error</strong><p className="diagnostics-error">{runtime.recentErrors.at(-1)?.message}</p></>}
        <button className="secondary-button" disabled={runtime.diagnosticsBusy} onClick={() => void runtime.saveDiagnostics()}>
          {runtime.diagnosticsBusy ? "Exportando…" : "Exportar diagnóstico"}
        </button>
        {runtime.diagnosticsPath && <p role="status">Guardado en {runtime.diagnosticsPath}</p>}
        {runtime.diagnosticsError && <p role="alert" className="field-error">{runtime.diagnosticsError}</p>}
        {virtualCamera && <><strong>{virtualCamera.title}</strong><p>{virtualCamera.help}</p><code>{runtime.command}</code></>}
      </div>
    </details>
  </footer>;
}
