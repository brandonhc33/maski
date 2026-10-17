import { useCallback, useRef, useState } from "react";
import { deleteBackgroundImage, saveBackgroundImage, saveBackgroundVideo } from "../lib/api";
import type { BackgroundAsset, BackgroundLibrary, ProcessingOptions } from "../lib/types";

/** Una lista por biblioteca: cada pestaña de Fondo sólo muestra, importa y borra en la suya. */
export type BackgroundLibraries = Record<BackgroundLibrary, BackgroundAsset[]>;

export function useBackgrounds(options: ProcessingOptions, updateOptions: (patch: Partial<ProcessingOptions>) => void) {
  const [backgrounds, setBackgrounds] = useState<BackgroundLibraries>({ background: [], standby: [] });
  const [backgroundsLoading, setBackgroundsLoading] = useState(true);
  const [backgroundImportTarget, setBackgroundImportTarget] = useState<BackgroundLibrary>("background");
  const [backgroundImporting, setBackgroundImporting] = useState(false);
  const [backgroundProgress, setBackgroundProgress] = useState("");
  const [backgroundDeletingId, setBackgroundDeletingId] = useState("");
  const [backgroundError, setBackgroundError] = useState("");
  const importTarget = useRef<BackgroundLibrary>("background");
  const fileInputRef = useRef<HTMLInputElement>(null);
  const initialize = useCallback((libraries: BackgroundLibraries) => {
    setBackgrounds(libraries);
    setBackgroundsLoading(false);
  }, []);
  const fail = useCallback((message: string) => {
    setBackgroundError(message);
    setBackgroundsLoading(false);
  }, []);

  function chooseImport(target: BackgroundLibrary) {
    importTarget.current = target;
    fileInputRef.current?.click();
  }
  async function importBackground(file: File | undefined) {
    if (!file) return;
    const target = importTarget.current;
    setBackgroundImportTarget(target);
    setBackgroundImporting(true);
    setBackgroundProgress("Copiando…");
    setBackgroundError("");
    try {
      const header = new Uint8Array(await file.slice(0, 30).arrayBuffer());
      // VP8X marca la animación en el bit 1; WebP estático conserva su ruta de imagen.
      const animatedWebp = String.fromCharCode(...header.slice(0, 4)) === "RIFF"
        && String.fromCharCode(...header.slice(8, 16)) === "WEBPVP8X" && (header[20] & 2) !== 0;
      const video = animatedWebp || file.type.startsWith("video/") || file.type === "image/gif" || /\.(mp4|webm|mov|mkv|gif)$/i.test(file.name);
      const imported = video ? await saveBackgroundVideo(file, target, setBackgroundProgress) : await saveBackgroundImage(file, target);
      setBackgrounds((current) => ({ ...current, [target]: [imported, ...current[target].filter((item) => item.id !== imported.id)] }));
      updateOptions(target === "standby" ? { standbyBackgroundId: imported.id } : { backgroundId: imported.id, mode: "image" });
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : String(error)); }
    finally {
      setBackgroundImporting(false);
      if (fileInputRef.current) fileInputRef.current.value = "";
    }
  }
  async function removeBackground(background: BackgroundAsset, library: BackgroundLibrary) {
    if (!window.confirm(`¿Eliminar el fondo “${background.name}”? Esta acción no se puede deshacer.`)) return;
    setBackgroundDeletingId(background.id);
    setBackgroundError("");
    try {
      await deleteBackgroundImage(background.id, library);
      const remaining = backgrounds[library].filter((item) => item.id !== background.id);
      setBackgrounds((current) => ({ ...current, [library]: current[library].filter((item) => item.id !== background.id) }));
      // Sólo cambia la selección de esta biblioteca; la otra no comparte archivos.
      if (library === "standby") {
        if (options.standbyBackgroundId === background.id) updateOptions({ standbyBackgroundId: null });
      } else if (options.backgroundId === background.id) {
        updateOptions({ backgroundId: remaining[0]?.id ?? null, ...(remaining.length === 0 ? { mode: "blur" } : {}) });
      }
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : String(error)); }
    finally { setBackgroundDeletingId(""); }
  }
  return { backgrounds, backgroundsLoading, backgroundImporting, backgroundImportTarget, backgroundProgress, backgroundDeletingId, backgroundError, fileInputRef, initialize, fail, chooseImport, importBackground, removeBackground };
}
export type BackgroundsController = ReturnType<typeof useBackgrounds>;
