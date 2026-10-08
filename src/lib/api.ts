import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import type { BackgroundAsset, CameraProfile, EngineStatus, ModelDescriptor, PreferencesStore, ProcessingOptions, SystemStatus, VideoDevice, VideoFormat } from "./types";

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
  selectedCamera: null,
  virtualCamera: null,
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

export async function startEngine(cameraPath: string, width: number, height: number, fps: number, modelId: string | null): Promise<EngineStatus> {
  return isTauri
    ? invoke("start_engine", { cameraPath, width, height, fps, modelId })
    : { ...mockEngine, selectedCamera: cameraPath, fps };
}

export async function stopEngine(): Promise<EngineStatus> {
  return isTauri ? invoke("stop_engine") : mockEngine;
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

type StoredBackgroundAsset = { id: string; name: string; thumbnailPath: string };

function backgroundFromStorage(asset: StoredBackgroundAsset): BackgroundAsset {
  return { id: asset.id, name: asset.name, dataUrl: convertFileSrc(asset.thumbnailPath) };
}

export async function listBackgroundImages(): Promise<BackgroundAsset[]> {
  if (!isTauri) return [];
  const assets = await invoke<StoredBackgroundAsset[]>("list_background_images");
  return assets.map(backgroundFromStorage);
}

export async function saveBackgroundImage(file: File): Promise<BackgroundAsset> {
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (!isTauri) {
    return {
      id: `${Date.now()}-${file.name}`,
      name: file.name,
      dataUrl: URL.createObjectURL(file),
    };
  }
  const asset = await invoke<StoredBackgroundAsset>("save_background_image", bytes, {
    headers: { "x-maski-file-name": encodeURIComponent(file.name) },
  });
  return backgroundFromStorage(asset);
}

export async function deleteBackgroundImage(backgroundId: string): Promise<void> {
  if (!isTauri) return;
  return invoke("delete_background_image", { backgroundId });
}

export async function getPreferences(): Promise<PreferencesStore> {
  return isTauri
    ? invoke("get_preferences")
    : { version: 4, profiles: [], activeProfileIds: {}, lastProfileId: null };
}

export async function saveProfile(profile: CameraProfile): Promise<PreferencesStore> {
  if (!isTauri) {
    const saved = { ...profile, id: profile.id || `profile-${Date.now()}` };
    return { version: 4, profiles: [saved], activeProfileIds: { [saved.cameraPath]: saved.id }, lastProfileId: saved.id };
  }
  return invoke("save_profile", { profile });
}

export async function deleteProfile(profileId: string): Promise<PreferencesStore> {
  return isTauri
    ? invoke("delete_profile", { profileId })
    : { version: 4, profiles: [], activeProfileIds: {}, lastProfileId: null };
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
