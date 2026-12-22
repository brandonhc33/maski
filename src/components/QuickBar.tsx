import { FlipHorizontal2, Smile, Video } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ProfilesController } from "../hooks/useProfiles";
import { HealthDetails } from "./HealthDetails";

/** Lo que se toca a menudo, bajo la vista previa: origen, volteo y estado. */
export function QuickBar({ profiles, runtime, onOpenOrigin }: { profiles: ProfilesController; runtime: EngineController; onOpenOrigin: () => void }) {
  const { camera, options, updateOptions } = profiles;
  const avatar = runtime.engine.source === "veadotube";
  const device = runtime.physicalCameras.find((item) => item.path === camera.cameraPath);
  return <div className="quick-bar">
    <button type="button" className="quick-button origin-button" onClick={onOpenOrigin} title="Cambiar de cámara o usar el avatar">
      {avatar ? <Smile size={18} /> : <Video size={18} />}<span>{avatar ? "Avatar de veadotube" : device?.name ?? "Sin webcam"}</span>
    </button>
    <button type="button" className="quick-button" aria-pressed={options.mirrorComposition}
      onClick={() => updateOptions({ mirrorComposition: !options.mirrorComposition })}
      title="Voltea toda la imagen que ven los demás, también la de espera">
      <FlipHorizontal2 size={18} />Voltear
    </button>
    <HealthDetails runtime={runtime} />
  </div>;
}
