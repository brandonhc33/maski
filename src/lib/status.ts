import type { EngineStatus, StageLatencies, SystemStatus } from "./types";

// Maski sólo publica en «Maski Virtual Camera»; los navegadores necesitan exclusive_caps=1.
export function virtualCameraProblem(system: SystemStatus) {
  if (!system.v4l2loopbackLoaded) return { label: "Falta la cámara virtual", title: "Preparar cámara virtual", help: "Carga v4l2loopback para publicar «Maski Virtual Camera»." };
  if (!system.virtualCameraDevice) return { label: "Falta la cámara virtual", title: "Preparar cámara virtual",
    help: "v4l2loopback está cargado sin «Maski Virtual Camera». Recargarlo elimina también sus otras cámaras virtuales (por ejemplo, la de OBS)." };
  if (system.virtualCameraExclusiveCaps === false) return { label: "Chrome no verá la cámara", title: "Activar exclusive_caps",
    help: `${system.virtualCameraDevice} no usa exclusive_caps=1: Chrome, Meet y Discord no la mostrarán. Cierra las aplicaciones que la usen y recarga el módulo.` };
  return null;
}

/** Qué ven los demás ahora mismo: pinta el marco, la placa y el botón principal. */
export type OnAir = "live" | "paused" | "off";
export function onAir(engine: EngineStatus): OnAir {
  if (engine.state !== "running") return "off";
  return engine.standby ? "paused" : "live";
}

const workStages: (keyof StageLatencies)[] = ["decode", "preprocess", "inference", "postprocess", "compose", "convert", "write"];
/** Suma de las medianas por etapa, sin la espera de la webcam; `null` sin medidas. */
export function frameCost(latency: StageLatencies) {
  const measured = workStages.map((stage) => latency[stage]?.p50Ms).filter((value) => value !== undefined);
  return measured.length ? measured.reduce((total, value) => total + value, 0) : null;
}
