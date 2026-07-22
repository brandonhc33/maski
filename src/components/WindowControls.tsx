import { getCurrentWindow } from "@tauri-apps/api/window";
import { Maximize2, Minus, X } from "lucide-react";

const appWindow = getCurrentWindow();

function runWindowAction(action: () => Promise<void>) {
  void action().catch((error) => {
    console.error("No se pudo controlar la ventana de Maski:", error);
  });
}

export function WindowControls() {
  return (
    <div className="window-controls" aria-label="Controles de ventana">
      <button
        type="button"
        className="window-control"
        onClick={() => runWindowAction(() => appWindow.minimize())}
        title="Minimizar"
        aria-label="Minimizar ventana"
      >
        <Minus size={16} strokeWidth={2} />
      </button>
      <button
        type="button"
        className="window-control"
        onClick={() => runWindowAction(() => appWindow.toggleMaximize())}
        title="Maximizar o restaurar"
        aria-label="Maximizar o restaurar ventana"
      >
        <Maximize2 size={14} strokeWidth={1.9} />
      </button>
      <button
        type="button"
        className="window-control window-close"
        onClick={() => runWindowAction(() => appWindow.close())}
        title="Cerrar"
        aria-label="Cerrar ventana"
      >
        <X size={17} strokeWidth={2} />
      </button>
    </div>
  );
}
