import { useCallback, useRef, useState } from "react";
import { deleteBackgroundImage, saveBackgroundImage } from "../lib/api";
import type { BackgroundAsset, ProcessingOptions } from "../lib/types";

export function useBackgrounds(options: ProcessingOptions, updateOptions: (patch: Partial<ProcessingOptions>) => void) {
  const [backgrounds, setBackgrounds] = useState<BackgroundAsset[]>([]);
  const [backgroundImporting, setBackgroundImporting] = useState(false);
  const [backgroundDeletingId, setBackgroundDeletingId] = useState("");
  const [backgroundError, setBackgroundError] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);
  const initialize = useCallback((assets: BackgroundAsset[]) => setBackgrounds(assets), []);

  async function importBackground(file: File | undefined) {
    if (!file) return;
    setBackgroundImporting(true);
    setBackgroundError("");
    try {
      const imported = await saveBackgroundImage(file);
      setBackgrounds((current) => [imported, ...current.filter((item) => item.id !== imported.id)]);
      updateOptions({ backgroundId: imported.id, mode: "image" });
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : "No se pudo importar la imagen."); }
    finally {
      setBackgroundImporting(false);
      if (fileInputRef.current) fileInputRef.current.value = "";
    }
  }
  async function removeBackground(background: BackgroundAsset) {
    if (!window.confirm(`¿Eliminar el fondo “${background.name}”? Esta acción no se puede deshacer.`)) return;
    setBackgroundDeletingId(background.id);
    setBackgroundError("");
    try {
      await deleteBackgroundImage(background.id);
      const remaining = backgrounds.filter((item) => item.id !== background.id);
      setBackgrounds(remaining);
      if (options.backgroundId === background.id) {
        updateOptions({ backgroundId: remaining[0]?.id ?? null, ...(remaining.length === 0 ? { mode: "blur" } : {}) });
      }
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : "No se pudo eliminar la imagen."); }
    finally { setBackgroundDeletingId(""); }
  }
  return { backgrounds, backgroundImporting, backgroundDeletingId, backgroundError, fileInputRef, initialize, importBackground, removeBackground };
}
export type BackgroundsController = ReturnType<typeof useBackgrounds>;
