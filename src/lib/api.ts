import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { AutostartStatus, BackgroundAsset, BackgroundLibrary, CameraProfile, EngineStatus, ModelDescriptor, PreferencesStore, PreferredExpression, ProcessingOptions, SourceKind, SystemStatus, VeadotubeExpressions, VideoDevice, VideoFormat } from "./types";

const isTauri = "__TAURI_INTERNALS__" in window;

/** Los comandos rechazan con el texto del error de Rust; `Error` queda para fallos del frontend. */
export function errorMessage(error: unknown, fallback: string): string {
  if (error instanceof Error) return error.message || fallback;
  return typeof error === "string" && error ? error : fallback;
}

const mockStatus: SystemStatus = {
  platform: "Browser preview",
  v4l2loopbackLoaded: false,
  virtualCameraDevice: null,
  virtualCameraExclusiveCaps: null,
  cudaAvailable: false,
  modelAvailable: false,
  modelPath: "models/model.onnx",
  activeModelId: null,
};

const mockEngine: EngineStatus = {
  state: "idle",
  source: "camera",
  standby: false,
  selectedCamera: null,
  virtualCamera: null,
  idleOutput: false,
  cameraConnected: false,
  consumerConnected: false,
  fps: 0,
  latency: { capture: null, decode: null, preprocess: null, inference: null, postprocess: null, compose: null, convert: null, write: null },
  backend: "NoopSegmenter",
  message: "Abre la aplicación con Tauri para acceder al hardware.",
};

export async function getSystemStatus(): Promise<SystemStatus> {
  return isTauri ? invoke("get_system_status") : mockStatus;
}

export async function listVideoDevices(): Promise<VideoDevice[]> {
  return isTauri ? invoke("list_video_devices") : [];
}

export async function listVideoFormats(cameraPath: string): Promise<VideoFormat[]> {
  return isTauri ? invoke("list_video_formats", { cameraPath }) : [];
}

export async function getEngineStatus(): Promise<EngineStatus> {
  return isTauri ? invoke("get_engine_status") : mockEngine;
}

/** También detiene la vista previa: Wayland no avisa de que está minimizada. */
export async function minimizeWindow(): Promise<void> {
  return invoke("minimize_window");
}

/** Encoge la ventana al modo mini, con más alto si `avatar`, o le devuelve su tamaño. */
export async function setMiniWindow(enabled: boolean, avatar: boolean): Promise<void> {
  if (isTauri) await invoke("set_mini_window", { enabled, avatar });
}

/** El siguiente JPEG de la vista previa; vacío si no llega ninguno en un segundo. */
export async function nextPreviewFrame(): Promise<ArrayBuffer> {
  return invoke("next_preview_frame");
}

export async function startEngine(cameraPath: string, width: number, height: number, fps: number, modelId: string | null): Promise<EngineStatus> {
  return isTauri
    ? invoke("start_engine", { cameraPath, width, height, fps, modelId })
    : { ...mockEngine, selectedCamera: cameraPath, fps };
}

export async function stopEngine(): Promise<EngineStatus> {
  return isTauri ? invoke("stop_engine") : mockEngine;
}

/** Con el motor en marcha cambia en caliente; si no, se usa al iniciar. */
export async function setSource(source: SourceKind, cameraPath: string, modelId: string | null): Promise<EngineStatus> {
  return isTauri ? invoke("set_source", { source, cameraPath, modelId }) : { ...mockEngine, source };
}

/** La fuente de un perfil; Rust pone su expresión con la primera lista de estados de veadotube. */
export async function applyProfileSource(source: SourceKind, cameraPath: string, modelId: string | null, expression: PreferredExpression | null): Promise<EngineStatus> {
  return isTauri ? invoke("apply_profile_source", { source, cameraPath, modelId, expression }) : { ...mockEngine, source };
}

export async function getVeadotubeExpressions(): Promise<VeadotubeExpressions> {
  return isTauri ? invoke("get_veadotube_expressions")
    : { connected: false, message: "Abre la aplicación con Tauri para conectar con veadotube.", groups: [] };
}

/** veadotube confirma el cambio con `veadotube-expressions-changed`. */
export async function setVeadotubeExpression(group: string, expression: string): Promise<void> {
  if (!isTauri) return;
  return invoke("set_veadotube_expression", { group, expression });
}

export async function setStandby(enabled: boolean): Promise<EngineStatus> {
  return isTauri ? invoke("set_standby", { enabled }) : mockEngine;
}

export async function virtualCameraCommand(): Promise<string> {
  return isTauri
    ? invoke("get_virtual_camera_command")
    : "sudo ./scripts/load-virtual-camera.sh";
}

export async function listModels(): Promise<ModelDescriptor[]> {
  return isTauri ? invoke("list_models") : [];
}

export async function selectModel(modelId: string): Promise<ModelDescriptor> {
  if (!isTauri) throw new Error("Los modelos sólo se administran dentro de Tauri.");
  return invoke("select_model", { modelId });
}

export async function downloadModel(modelId: string): Promise<ModelDescriptor> {
  if (!isTauri) throw new Error("Los modelos sólo se descargan dentro de la aplicación instalada.");
  return invoke("download_model", { modelId, licenseAccepted: true });
}

export async function setProcessingOptions(options: ProcessingOptions): Promise<void> {
  if (!isTauri) return;
  return invoke("set_processing_options", { options });
}

type StoredBackgroundAsset = Omit<BackgroundAsset, "dataUrl"> & { thumbnailPath: string };

function backgroundFromStorage(asset: StoredBackgroundAsset): BackgroundAsset {
  return { id: asset.id, name: asset.name, dataUrl: convertFileSrc(asset.thumbnailPath), kind: asset.kind, videoHeights: asset.videoHeights, videoVariants: asset.videoVariants ?? [], durationSeconds: asset.durationSeconds };
}

export async function listBackgroundImages(library: BackgroundLibrary): Promise<BackgroundAsset[]> {
  if (!isTauri) return [];
  const assets = await invoke<StoredBackgroundAsset[]>("list_background_images", { library });
  return assets.map(backgroundFromStorage);
}

export async function saveBackgroundImage(file: File, library: BackgroundLibrary): Promise<BackgroundAsset> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (!isTauri) {
    return {
      id: `${Date.now()}-${file.name}`,
      name: file.name,
      dataUrl: URL.createObjectURL(file),
      kind: "image", videoHeights: [], videoVariants: [], durationSeconds: null,
    };
  }
  const asset = await invoke<StoredBackgroundAsset>("save_background_image", bytes, {
    headers: { "x-maski-file-name": encodeURIComponent(file.name), "x-maski-library": library },
  });
  return backgroundFromStorage(asset);
}

/** Sólo mantiene en memoria el fragmento de 8 MiB que está enviando. */
export async function saveBackgroundVideo(file: File, library: BackgroundLibrary, progress: (message: string) => void): Promise<BackgroundAsset> {
  if (file.size === 0 || file.size > 200 * 1024 * 1024) throw new Error("El video debe pesar entre 1 byte y 200 MB");
  if (!isTauri) throw new Error("Los videos sólo se importan dentro de Tauri.");
  const uploadId = await invoke<number>("begin_video_upload");
  let unlisten: (() => void) | undefined;
  let complete = false;
  try {
    unlisten = await listen<{ uploadId: number; stage: string; fraction: number }>("background-import-progress", ({ payload }) => {
      if (payload.uploadId === uploadId && payload.stage === "normalizing") progress(`Normalizando ${Math.round(payload.fraction * 100)} %`);
    });
    progress("Copiando 0 %");
    const chunkSize = 8 * 1024 * 1024;
    for (let offset = 0; offset < file.size; offset += chunkSize) {
      const bytes = new Uint8Array(await file.slice(offset, offset + chunkSize).arrayBuffer());
      await invoke("append_video_upload", bytes, { headers: { "x-maski-upload-id": String(uploadId), "x-maski-offset": String(offset) } });
      progress(`Copiando ${Math.round(Math.min(offset + bytes.length, file.size) / file.size * 100)} %`);
    }
    progress("Normalizando 0 %");
    const asset = await invoke<StoredBackgroundAsset>("import_background_video", { uploadId, fileName: file.name, library });
    complete = true;
    return backgroundFromStorage(asset);
  } finally {
    unlisten?.();
    if (!complete) await invoke("cancel_video_upload", { uploadId }).catch(() => undefined);
  }
}

/** Devuelve el nombre como quedó guardado. */
export async function renameBackgroundImage(backgroundId: string, library: BackgroundLibrary, name: string): Promise<string> {
  if (!isTauri) return name;
  return invoke("rename_background_image", { backgroundId, library, name });
}

export async function deleteBackgroundImage(backgroundId: string, library: BackgroundLibrary): Promise<void> {
  if (!isTauri) return;
  return invoke("delete_background_image", { backgroundId, library });
}

export async function getPreferences(): Promise<PreferencesStore> {
  return isTauri
    ? invoke("get_preferences")
    : { version: 8, profiles: [], activeProfileIds: {}, lastProfileId: null };
}

/** `startup` marca o desmarca el perfil de inicio; sin él no se toca. */
export async function saveProfile(profile: CameraProfile, startup?: boolean): Promise<PreferencesStore> {
  if (!isTauri) {
    const saved = { ...profile, id: profile.id || `profile-${Date.now()}` };
    return { version: 8, profiles: [saved], activeProfileIds: { [saved.cameraPath]: saved.id }, lastProfileId: saved.id, startupProfileId: startup ? saved.id : null };
  }
  return invoke("save_profile", { profile, startup });
}

/** `ids`: los perfiles de la webcam en uso, en su orden nuevo. */
export async function reorderProfiles(ids: string[]): Promise<PreferencesStore | null> {
  return isTauri ? invoke("reorder_profiles", { ids }) : null;
}

export async function deleteProfile(profileId: string): Promise<PreferencesStore> {
  return isTauri
    ? invoke("delete_profile", { profileId })
    : { version: 8, profiles: [], activeProfileIds: {}, lastProfileId: null };
}

const mockAutostart: AutostartStatus = { enabled: false, path: "~/.config/autostart/maski.desktop", otherExecutable: null };

export async function getAutostart(): Promise<AutostartStatus> {
  return isTauri ? invoke("get_autostart") : mockAutostart;
}

export async function setAutostart(enabled: boolean): Promise<AutostartStatus> {
  return isTauri ? invoke("set_autostart", { enabled }) : { ...mockAutostart, enabled };
}

export async function exportDiagnostics(): Promise<string> {
  if (isTauri) return invoke("export_diagnostics");
  const fileName = "maski-diagnostico-navegador.json";
  const json = JSON.stringify({ system: mockStatus, engine: mockEngine, recentErrors: [] }, null, 2);
  const url = URL.createObjectURL(new Blob([json], { type: "application/json" }));
  const link = document.createElement("a");
  link.href = url;
  link.download = fileName;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  return fileName;
}

export async function getRecentErrors(): Promise<{ timestampMs: number; message: string }[]> {
  return isTauri ? invoke("get_recent_errors") : [];
}
