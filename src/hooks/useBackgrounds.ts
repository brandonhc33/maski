import { useCallback, useRef, useState } from "react";
import { deleteBackgroundImage, saveBackgroundImage, saveBackgroundVideo } from "../lib/api";
import type { BackgroundAsset, ProcessingOptions } from "../lib/types";

export function useBackgrounds(options: ProcessingOptions, updateOptions: (patch: Partial<ProcessingOptions>) => void) {
  const [backgrounds, setBackgrounds] = useState<BackgroundAsset[]>([]);
  const [backgroundsLoading, setBackgroundsLoading] = useState(true);
  const [backgroundImporting, setBackgroundImporting] = useState(false);
  const [backgroundProgress, setBackgroundProgress] = useState("");
  const [backgroundDeletingId, setBackgroundDeletingId] = useState("");
  const [backgroundError, setBackgroundError] = useState("");
  const fileInputRef = useRef<HTMLInputElement>(null);
  const initialize = useCallback((assets: BackgroundAsset[]) => {
    setBackgrounds(assets);
    setBackgroundsLoading(false);
  }, []);
  const fail = useCallback((message: string) => {
    setBackgroundError(message);
    setBackgroundsLoading(false);
  }, []);

  async function importBackground(file: File | undefined) {
    if (!file) return;
    setBackgroundImporting(true);
    setBackgroundProgress("Copiando…");
    setBackgroundError("");
    try {
      const header = new Uint8Array(await file.slice(0, 30).arrayBuffer());
      // VP8X marca la animación en el bit 1; WebP estático conserva su ruta de imagen.
      const animatedWebp = String.fromCharCode(...header.slice(0, 4)) === "RIFF"
        && String.fromCharCode(...header.slice(8, 16)) === "WEBPVP8X" && (header[20] & 2) !== 0;
      const video = animatedWebp || file.type.startsWith("video/") || file.type === "image/gif" || /\.(mp4|webm|mov|mkv|gif)$/i.test(file.name);
      const imported = video ? await saveBackgroundVideo(file, setBackgroundProgress) : await saveBackgroundImage(file);
      setBackgrounds((current) => [imported, ...current.filter((item) => item.id !== imported.id)]);
      updateOptions({ backgroundId: imported.id, mode: "image" });
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : String(error)); }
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
    } catch (error) { setBackgroundError(error instanceof Error ? error.message : String(error)); }
    finally { setBackgroundDeletingId(""); }
  }
  return { backgrounds, backgroundsLoading, backgroundImporting, backgroundProgress, backgroundDeletingId, backgroundError, fileInputRef, initialize, fail, importBackground, removeBackground };
}
export type BackgroundsController = ReturnType<typeof useBackgrounds>;
