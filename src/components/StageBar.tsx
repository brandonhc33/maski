import { Pause, Play, Power } from "lucide-react";
import type { BackgroundsController } from "../hooks/useBackgrounds";
import type { EngineController } from "../hooks/useEngine";
import { useLasting } from "../hooks/useLasting";
import type { ProfilesController } from "../hooks/useProfiles";
import { onAir } from "../lib/status";

/** Qué está pasando, en palabras, y el botón para cambiarlo. */
export function StageBar({ profiles, runtime, library }: { profiles: ProfilesController; runtime: EngineController; library: BackgroundsController }) {
  const { camera, options } = profiles;
  const { engine, operationBusy, modelSwitching } = runtime;
  const state = onAir(engine);
  const avatar = engine.source === "veadotube";
  const waiting = operationBusy || modelSwitching || engine.state === "starting" || engine.state === "stopping";
  const showWaiting = useLasting(waiting);
  const background = options.mode === "image"
    ? library.backgrounds.background.find((item) => item.id === options.backgroundId)?.name ?? "imagen"
    : options.mode === "blur" ? "desenfoque" : "color";

  let title: string;
  let detail: string;
  if (engine.state === "starting") [title, detail] = ["Encendiendo la cámara", "Tarda unos segundos."];
  else if (engine.state === "stopping") [title, detail] = ["Apagando la cámara", "Tus apps pasarán a ver la imagen de espera."];
  else if (engine.state === "error") [title, detail] = ["No se pudo usar la cámara", "Revisa el aviso y vuelve a encenderla."];
  else if (state === "off") [title, detail] = ["Tu cámara está apagada", engine.idleOutput ? "Las apps ven tu imagen de espera." : "Las apps no reciben imagen."];
  else if (state === "paused") [title, detail] = ["Estás en pausa", engine.consumerConnected ? "Quien te mira ve tu imagen de espera." : "Se muestra tu imagen de espera."];
  else if (!engine.cameraConnected) [title, detail] = avatar ? ["Esperando a veadotube", engine.message] : ["Buscando la webcam", "Se muestra tu imagen de espera hasta que vuelva."];
  else [title, detail] = [engine.consumerConnected ? engine.consumerApp ? `${engine.consumerApp} te está viendo` : "Te están viendo" : "Lista, nadie te ve todavía",
    avatar ? "Con tu avatar de veadotube" : `Fondo: ${background}`];

  const toggle = state === "off" ? runtime.togglePreview : runtime.toggleStandby;
  return <section className="stage-bar" aria-label="Estado de la cámara">
    <div className="stage-status" role="status" title={engine.message}><strong>{title}</strong><span>{detail}</span></div>
    {state !== "off" && <button type="button" className="secondary-button power-button" onClick={() => void runtime.togglePreview()} disabled={waiting}
      title="Apaga la webcam y el modelo. Tus apps siguen viendo la imagen de espera.">
      <Power size={18} />Apagar
    </button>}
    <button type="button" className={`primary-button is-${state}`} onClick={() => void toggle()}
      disabled={waiting || (state === "off" && !camera.cameraPath && !avatar)}
      title={state === "live" ? "Muestra tu imagen de espera sin cortar la cámara virtual" : undefined}>
      {state === "live" ? <Pause size={18} fill="currentColor" /> : <Play size={18} fill="currentColor" />}
      {showWaiting ? "Espera…" : state === "live" ? "Pausar" : state === "paused" ? "Volver" : "Encender"}
    </button>
  </section>;
}
