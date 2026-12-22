import { useCallback, useRef, useState } from "react";
import { deleteBackgroundImage, renameBackgroundImage, saveBackgroundImage, saveBackgroundVideo } from "../lib/api";
import type { BackgroundAsset, BackgroundLibrary, ProcessingOptions } from "../lib/types";

/** Una lista por biblioteca: cada pestaña de Fondo sólo muestra, importa y borra en la suya. */
export type BackgroundLibraries = Record<BackgroundLibrary, BackgroundAsset[]>;

/** Fondos a mano en el modo mini. Son de este equipo, no del perfil, como el tema. */
export const MAX_PINNED = 4;
const pinnedKey = "maski-pinned-backgrounds";

function readPinned(): string[] {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(pinnedKey) ?? "[]");
    return Array.isArray(saved) ? saved.filter((id) => typeof id === "string") : [];
  } catch { return []; }
}

export function useBackgrounds(options: ProcessingOptions, updateOptions: (patch: Partial<ProcessingOptions>) => void) {
  const [backgrounds, setBackgrounds] = useState<BackgroundLibraries>({ background: [], standby: [] });
  const [backgroundsLoading, setBackgroundsLoading] = useState(true);
  const [backgroundImportTarget, setBackgroundImportTarget] = useState<BackgroundLibrary>("background");
  const [backgroundImporting, setBackgroundImporting] = useState(false);
  const [backgroundProgress, setBackgroundProgress] = useState("");
  const [backgroundDeletingId, setBackgroundDeletingId] = useState("");
  const [backgroundError, setBackgroundError] = useState("");
  const [savedPins, setSavedPins] = useState(readPinned);
  // Los fondos ya eliminados no ocupan un puesto.
  const pinned = savedPins.filter((id) => backgrounds.background.some((item) => item.id === id)).slice(0, MAX_PINNED);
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

  function togglePin(id: string) {
    const next = pinned.includes(id) ? pinned.filter((item) => item !== id) : [...pinned, id];
    if (next.length > MAX_PINNED) return;
    setSavedPins(next);
    try { localStorage.setItem(pinnedKey, JSON.stringify(next)); }
    catch { /* Sin almacenamiento, duran lo que la ventana. */ }
  }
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
  async function renameBackground(background: BackgroundAsset, library: BackgroundLibrary, name: string): Promise<boolean> {
    setBackgroundError("");
    try {
      const saved = await renameBackgroundImage(background.id, library, name);
      setBackgrounds((current) => ({ ...current, [library]: current[library].map((item) => item.id === background.id ? { ...item, name: saved } : item) }));
      return true;
    } catch (error) {
      setBackgroundError(error instanceof Error ? error.message : String(error));
      return false;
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
  return { backgrounds, pinned, togglePin, backgroundsLoading, backgroundImporting, backgroundImportTarget, backgroundProgress, backgroundDeletingId, backgroundError, fileInputRef, initialize, fail, chooseImport, importBackground, renameBackground, removeBackground };
}
export type BackgroundsController = ReturnType<typeof useBackgrounds>;
