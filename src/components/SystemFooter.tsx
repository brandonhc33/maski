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
export function SystemFooter({ runtime }: { runtime: EngineController }) {
  const { system, engine } = runtime;
  return <footer className="system-footer" aria-label="Estado del sistema">
    <div className="system-footer-statuses">
      <StatusPill active={system.cudaAvailable} activeLabel="CUDA" inactiveLabel="CPU" />
      <StatusPill active={system.v4l2loopbackLoaded} activeLabel="Loopback" inactiveLabel="Sin loopback" />
      <StatusPill active={system.modelAvailable} activeLabel="Modelo" inactiveLabel="Sin modelo" />
      <StatusPill active={engine.cameraConnected} activeLabel="Webcam" inactiveLabel={engine.state === "running" ? "Reconectando" : "Sin webcam"} />
      <StatusPill active={engine.consumerConnected} activeLabel="Consumidor" inactiveLabel="Sin consumidor" />
    </div>
    <details className="diagnostics">
      <summary title="Ver latencias por etapa y comando de cámara virtual">{engine.fps || 0} FPS · IA p50 {engine.latency.inference?.p50Ms.toFixed(1) ?? "—"} ms</summary>
      <div className="diagnostics-popover">
        <strong>Latencias por etapa (ms)</strong>
        <p>p50 · {formatLatency(engine.latency, "p50Ms")}</p><p>p95 · {formatLatency(engine.latency, "p95Ms")}</p>
        {!system.v4l2loopbackLoaded && <><strong>Preparar cámara virtual</strong><code>{runtime.command}</code></>}
      </div>
    </details>
  </footer>;
}
