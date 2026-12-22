import { useEffect, useState, type ReactNode } from "react";
import { Check, Copy } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import { WindowControls } from "./WindowControls";

/** Primer uso: lo que falta para que la cámara funcione, paso a paso. */
export function SetupGuide({ profiles, runtime, onClose }: { profiles: ProfilesController; runtime: EngineController; onClose: () => void }) {
  const { system, command, downloadableModel, modelDownloading, downloadProgress, modelError, refreshSystem } = runtime;
  const [copied, setCopied] = useState("");
  const [chosen, setChosen] = useState(false);
  const cameraReady = Boolean(system.virtualCameraDevice);
  const current = !cameraReady ? 0 : !system.modelAvailable ? 1 : !chosen ? 2 : 3;

  // El comando se ejecuta en una terminal: aquí sólo se espera a que aparezca.
  useEffect(() => {
    if (cameraReady) return;
    const timer = window.setInterval(() => void refreshSystem(), 2000);
    return () => window.clearInterval(timer);
  }, [cameraReady, refreshSystem]);

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setCopied("Copiado. Pégalo en una terminal.");
    } catch { setCopied("No se pudo copiar. Selecciona el comando a mano."); }
  }
  const total = downloadProgress?.totalBytes ?? 0;
  const steps: { name: string; done: string; body: ReactNode }[] = [
    { name: "Crear la cámara virtual", done: "Detectada", body: <>
      <p>Pega este comando en una terminal. Maski sigue solo cuando la detecta.</p>
      <code>{command}</code>
      <button type="button" className="primary-button" onClick={() => void copy()}><Copy size={17} />Copiar comando</button>
      <span className="field-help" role="status">{copied}</span>
    </> },
    { name: "Descargar el modelo", done: "Descargado", body: downloadableModel ? <>
      <p>Recorta tu silueta sin enviar nada a internet. Pesa {(downloadableModel.sizeBytes / 1024 / 1024).toLocaleString("es", { maximumFractionDigits: 1 })} MB y usa la licencia {downloadableModel.license}.</p>
      <button type="button" className="primary-button" onClick={() => void runtime.downloadAvailableModel(downloadableModel)} disabled={modelDownloading}>{modelDownloading ? "Descargando…" : "Ver licencia y descargar"}</button>
      {modelDownloading && <progress aria-label="Descarga del modelo" value={total ? downloadProgress?.downloadedBytes : undefined} max={total || undefined} />}
      {modelError && <p className="field-error" role="alert">{modelError}</p>}
    </> : <p>No hay un modelo compatible para descargar. Puedes seguir y revisarlo después en Recorte.</p> },
    { name: "Elegir cómo quieres verte", done: "Desenfoque", body: <>
      <p>Empieza con el fondo desenfocado. Después puedes cambiarlo por una imagen o un video.</p>
      <button type="button" className="primary-button" onClick={() => { profiles.updateOptions({ mode: "blur" }); setChosen(true); }}>Usar desenfoque</button>
    </> },
  ];
  return <section className="setup-guide" aria-labelledby="setup-title">
    <header className="topbar" data-tauri-drag-region>
      <div className="title-lockup" data-tauri-drag-region><img src="/brand/maski-simbolo.png" alt="" /><strong>Maski</strong></div>
      <div className="topbar-actions"><WindowControls /></div>
    </header>
    <div className="setup-body">
      <div><h1 id="setup-title">Tu cámara, sin distracciones</h1><p>Tres pasos, una sola vez. El video nunca sale de tu equipo.</p></div>
      <ol>{steps.map((step, index) => {
        const done = index < current;
        return <li key={step.name} className={done ? "is-done" : index === current ? "is-current" : ""} aria-current={index === current ? "step" : undefined}>
          <div className="setup-step"><span className="setup-mark" aria-hidden="true">{done ? <Check size={16} strokeWidth={3} /> : index + 1}</span><h2>{step.name}</h2>{done && <span>{step.done}</span>}</div>
          {index === current && <div className="setup-detail">{step.body}</div>}
        </li>;
      })}</ol>
      <button type="button" className={current === 3 ? "primary-button setup-finish" : "setup-skip"} onClick={onClose}>{current === 3 ? "Abrir Maski" : "Saltar por ahora"}</button>
    </div>
  </section>;
}
