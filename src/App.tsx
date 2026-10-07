import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  Camera,
  CheckCircle2,
  CircleAlert,
  Cpu,
  Gauge,
  Download,
  FlipHorizontal2,
  ImagePlus,
  Plus,
  Play,
  RefreshCw,
  Square,
  Trash2,
  WandSparkles,
} from "lucide-react";
import {
  getEngineStatus,
  getPreferences,
  getSystemStatus,
  listBackgroundImages,
  listModels,
  listVideoDevices,
  listVideoFormats,
  saveBackgroundImage,
  saveProfile,
  deleteBackgroundImage,
  deleteProfile,
  downloadModel,
  selectModel,
  setProcessingOptions,
  startEngine,
  stopEngine,
  virtualCameraCommand,
} from "./lib/api";
import type {
  BackgroundAsset,
  CameraProfile,
  EngineStatus,
  StageLatencies,
  ModelDescriptor,
  SystemStatus,
  VideoDevice,
  VideoFormat,
} from "./lib/types";
import { StatusPill } from "./components/StatusPill";
import { WindowControls } from "./components/WindowControls";

const initialSystem: SystemStatus = {
  platform: "Detectando…",
  v4l2loopbackLoaded: false,
  virtualCameraDevice: null,
  cudaAvailable: false,
  modelAvailable: false,
  modelPath: "models/model.onnx",
  activeModelId: null,
};

const initialEngine: EngineStatus = {
  state: "idle",
  selectedCamera: null,
  virtualCamera: null,
  cameraConnected: false,
  consumerConnected: false,
  fps: 0,
  latency: { capture: null, decode: null, preprocess: null, inference: null, postprocess: null, compose: null, convert: null, write: null },
  backend: "NoopSegmenter",
  message: "Motor detenido",
};

type PreviewState = "idle" | "connecting" | "active" | "error";
type SegmentationState = "idle" | "loading" | "ready" | "error";
type BackgroundMode = "transparent" | "blur" | "color" | "image";

const fallbackResolutions = ["1280x720", "1920x1080", "640x480"];
const fallbackFrameRates = [30, 60, 24];

function snapPercentage(value: number, min = 0, max = 100) {
  return Math.min(max, Math.max(min, Math.round(value / 5) * 5));
}

function cameraErrorMessage(error: unknown) {
  if (error instanceof DOMException) {
    switch (error.name) {
      case "NotAllowedError":
      case "SecurityError":
        return "No se concedió permiso para usar la cámara.";
      case "NotFoundError":
        return "La cámara seleccionada ya no está disponible.";
      case "NotReadableError":
      case "AbortError":
        return "No se pudo abrir la cámara. Puede estar siendo usada por otra aplicación.";
      case "OverconstrainedError":
        return "La cámara no admite la resolución o los FPS seleccionados.";
      default:
        return `No se pudo iniciar la cámara: ${error.message}`;
    }
  }
  return error instanceof Error ? error.message : "No se pudo iniciar la cámara.";
}

type NativePreviewFrame = { dataUrl: string; width: number; height: number };

const latencyStages: { key: keyof StageLatencies; label: string }[] = [
  { key: "capture", label: "captura" },
  { key: "decode", label: "decodificación" },
  { key: "preprocess", label: "preproceso" },
  { key: "inference", label: "inferencia" },
  { key: "postprocess", label: "posproceso" },
  { key: "compose", label: "composición" },
  { key: "convert", label: "conversión" },
  { key: "write", label: "escritura" },
];

function formatLatency(latency: StageLatencies, percentile: "p50Ms" | "p95Ms") {
  return latencyStages
    .map(({ key, label }) => `${label} ${latency[key]?.[percentile].toFixed(1) ?? "—"}`)
    .join(" · ");
}

function App() {
  const [system, setSystem] = useState<SystemStatus>(initialSystem);
  const [engine, setEngine] = useState<EngineStatus>(initialEngine);
  const [devices, setDevices] = useState<VideoDevice[]>([]);
  const [videoFormats, setVideoFormats] = useState<VideoFormat[]>([]);
  const [formatsBusy, setFormatsBusy] = useState(false);
  const [formatsError, setFormatsError] = useState("");
  const [selectedCamera, setSelectedCamera] = useState("");
  const [resolution, setResolution] = useState("1280x720");
  const [targetFps, setTargetFps] = useState("30");
  const [backgroundMode, setBackgroundMode] = useState<BackgroundMode>("blur");
  const [backgroundColor, setBackgroundColor] = useState("#7654d6");
  const [blurStrength, setBlurStrength] = useState(50);
  const [detectionSensitivity, setDetectionSensitivity] = useState(65);
  const [edgeSoftness, setEdgeSoftness] = useState(40);
  const [temporalSmoothing, setTemporalSmoothing] = useState(65);
  const [brightness, setBrightness] = useState(100);
  const [contrast, setContrast] = useState(100);
  const [mirrorCamera, setMirrorCamera] = useState(false);
  const [mirrorBackground, setMirrorBackground] = useState(false);
  const [prioritizeFrameRate, setPrioritizeFrameRate] = useState(false);
  const [backgrounds, setBackgrounds] = useState<BackgroundAsset[]>([]);
  const [selectedBackgroundId, setSelectedBackgroundId] = useState("");
  const [backgroundImporting, setBackgroundImporting] = useState(false);
  const [backgroundDeletingId, setBackgroundDeletingId] = useState("");
  const [backgroundError, setBackgroundError] = useState("");
  const [command, setCommand] = useState("");
  const [busy, setBusy] = useState(false);
  const [devicesBusy, setDevicesBusy] = useState(false);
  const [previewState, setPreviewState] = useState<PreviewState>("idle");
  const [previewError, setPreviewError] = useState("");
  const [actualFormat, setActualFormat] = useState("");
  const [segmentationState, setSegmentationState] = useState<SegmentationState>("idle");
  const [segmentationProgress, setSegmentationProgress] = useState("");
  const [segmentationError, setSegmentationError] = useState("");
  const [models, setModels] = useState<ModelDescriptor[]>([]);
  const [activeModelId, setActiveModelId] = useState("");
  const [modelSwitching, setModelSwitching] = useState(false);
  const [modelDownloading, setModelDownloading] = useState(false);
  const [modelError, setModelError] = useState("");
  const [profiles, setProfiles] = useState<CameraProfile[]>([]);
  const [activeProfileId, setActiveProfileId] = useState("");
  const [profileSaving, setProfileSaving] = useState(false);
  const [profileError, setProfileError] = useState("");

  const previewImageRef = useRef<HTMLImageElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const segmentationRunRef = useRef(0);
  const preferencesReadyRef = useRef(false);

  const physicalCameras = useMemo(
    () => devices.filter((device) => !device.isVirtual),
    [devices],
  );

  const resolutionOptions = useMemo(() => {
    if (videoFormats.length === 0) return fallbackResolutions;
    return [...new Set(videoFormats.map((format) => `${format.width}x${format.height}`))];
  }, [videoFormats]);

  const frameRateOptions = useMemo(() => {
    if (videoFormats.length === 0) return fallbackFrameRates;
    const [width, height] = resolution.split("x").map(Number);
    const frameRates = new Set(
      videoFormats
        .filter((format) => format.width === width && format.height === height)
        .flatMap((format) => format.frameRates),
    );
    if (frameRates.size === 0) return fallbackFrameRates;
    return [...frameRates].sort((left, right) => {
      if (left === 30) return -1;
      if (right === 30) return 1;
      return right - left;
    });
  }, [resolution, videoFormats]);

  const selectedPixelFormats = useMemo(() => {
    const [width, height] = resolution.split("x").map(Number);
    const fps = Number(targetFps);
    return [...new Set(
      videoFormats
        .filter((format) => format.width === width
          && format.height === height
          && (format.frameRates.length === 0 || format.frameRates.includes(fps)))
        .map((format) => format.pixelFormat),
    )];
  }, [resolution, targetFps, videoFormats]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void setProcessingOptions({
        mode: backgroundMode,
        color: backgroundColor,
        blurStrength,
        detectionSensitivity,
        edgeSoftness,
        temporalSmoothing,
        brightness,
        contrast,
        backgroundId: selectedBackgroundId || null,
        mirrorCamera,
        mirrorBackground,
        prioritizeFrameRate,
      }).catch((error) => {
        setBackgroundError(error instanceof Error ? error.message : "No se pudieron aplicar los efectos.");
      });
    }, 60);
    return () => window.clearTimeout(timer);
  }, [backgroundMode, backgroundColor, blurStrength, detectionSensitivity, edgeSoftness, temporalSmoothing, brightness, contrast, selectedBackgroundId, mirrorCamera, mirrorBackground, prioritizeFrameRate]);

  useEffect(() => {
    let cancelled = false;
    setVideoFormats([]);
    setFormatsError("");
    if (!selectedCamera) {
      setFormatsBusy(false);
      return () => { cancelled = true; };
    }

    setFormatsBusy(true);
    void listVideoFormats(selectedCamera)
      .then((formats) => {
        if (cancelled) return;
        setVideoFormats(formats);
        if (formats.length === 0) {
          setFormatsError("La cámara no anunció modos discretos; se usarán opciones compatibles habituales.");
          return;
        }
        const resolutions = new Set(formats.map((format) => `${format.width}x${format.height}`));
        setResolution((current) => resolutions.has(current)
          ? current
          : resolutions.has("1280x720") ? "1280x720" : [...resolutions][0]);
      })
      .catch((error) => {
        if (!cancelled) {
          setFormatsError(error instanceof Error ? error.message : "No se pudieron consultar los formatos V4L2.");
        }
      })
      .finally(() => {
        if (!cancelled) setFormatsBusy(false);
      });

    return () => { cancelled = true; };
  }, [selectedCamera]);

  useEffect(() => {
    if (videoFormats.length === 0 || frameRateOptions.length === 0) return;
    setTargetFps((current) => frameRateOptions.includes(Number(current))
      ? current
      : String(frameRateOptions.includes(30) ? 30 : frameRateOptions[0]));
  }, [frameRateOptions, videoFormats]);

  useEffect(() => {
    if (!preferencesReadyRef.current || !selectedCamera || !activeModelId) return;
    const timer = window.setTimeout(() => {
      setProfileSaving(true);
      setProfileError("");
      void persistCurrentProfile()
        .catch((error) => setProfileError(error instanceof Error ? error.message : "No se pudo guardar el perfil."))
        .finally(() => setProfileSaving(false));
    }, 450);
    return () => window.clearTimeout(timer);
  }, [activeProfileId, selectedCamera, resolution, targetFps, activeModelId, backgroundMode, backgroundColor, blurStrength, detectionSensitivity, edgeSoftness, temporalSmoothing, brightness, contrast, selectedBackgroundId, mirrorCamera, mirrorBackground, prioritizeFrameRate]);

  function applyDevices(nextDevices: VideoDevice[]) {
    setDevices(nextDevices);
    const nextPhysical = nextDevices.filter((device) => !device.isVirtual);
    setSelectedCamera((current) => {
      if (current && nextPhysical.some((device) => device.path === current)) return current;
      return nextPhysical[0]?.path ?? "";
    });
  }

  function applyBackgrounds(nextBackgrounds: BackgroundAsset[]) {
    setBackgrounds(nextBackgrounds);
    setSelectedBackgroundId((current) => {
      if (current && nextBackgrounds.some((background) => background.id === current)) return current;
      return nextBackgrounds[0]?.id ?? "";
    });
  }

  function applyProfile(profile: CameraProfile, availableModels = models) {
    setActiveProfileId(profile.id);
    setSelectedCamera(profile.cameraPath);
    setResolution(`${profile.width}x${profile.height}`);
    setTargetFps(String(profile.fps));
    setBackgroundMode(profile.mode);
    setBackgroundColor(profile.color);
    setBlurStrength(snapPercentage(profile.blurStrength));
    setDetectionSensitivity(snapPercentage(profile.detectionSensitivity));
    setEdgeSoftness(snapPercentage(profile.edgeSoftness));
    setTemporalSmoothing(snapPercentage(profile.temporalSmoothing ?? 65));
    setBrightness(snapPercentage(profile.brightness ?? 100, 50, 150));
    setContrast(snapPercentage(profile.contrast ?? 100, 50, 150));
    setSelectedBackgroundId(profile.backgroundId ?? "");
    setMirrorCamera(profile.mirrorCamera ?? false);
    setMirrorBackground(profile.mirrorBackground ?? false);
    setPrioritizeFrameRate(profile.prioritizeFrameRate ?? false);
    if (availableModels.some((model) => model.id === profile.modelId && model.available && model.compatible)) {
      setActiveModelId(profile.modelId);
    }
  }

  function currentProfile(id: string, name: string): CameraProfile {
    const [width, height] = resolution.split("x").map(Number);
    return {
      id,
      name,
      cameraPath: selectedCamera,
      width,
      height,
      fps: Number(targetFps),
      modelId: activeModelId,
      mode: backgroundMode,
      color: backgroundColor,
      blurStrength,
      detectionSensitivity,
      edgeSoftness,
      temporalSmoothing,
      brightness,
      contrast,
      backgroundId: selectedBackgroundId || null,
      mirrorCamera,
      mirrorBackground,
      prioritizeFrameRate,
    };
  }

  async function persistCurrentProfile() {
    if (!selectedCamera || !activeModelId) return null;
    const existing = profiles.find((profile) => profile.id === activeProfileId && profile.cameraPath === selectedCamera);
    const cameraName = physicalCameras.find((device) => device.path === selectedCamera)?.name ?? selectedCamera;
    const store = await saveProfile(currentProfile(existing?.id ?? "", existing?.name ?? `Predeterminado · ${cameraName}`));
    setProfiles(store.profiles);
    setActiveProfileId(store.lastProfileId ?? "");
    return store;
  }

  async function refreshDevices(showIndicator = false) {
    if (showIndicator) setDevicesBusy(true);
    try {
      applyDevices(await listVideoDevices());
    } finally {
      if (showIndicator) setDevicesBusy(false);
    }
  }

  async function refresh() {
    setBusy(true);
    try {
      const [nextSystem, nextDevices, nextEngine, nextCommand, nextBackgrounds, nextModels, preferences] = await Promise.all([
        getSystemStatus(),
        listVideoDevices(),
        getEngineStatus(),
        virtualCameraCommand(),
        listBackgroundImages(),
        listModels(),
        getPreferences(),
      ]);
      setSystem(nextSystem);
      setDevices(nextDevices);
      applyBackgrounds(nextBackgrounds);
      setModels(nextModels);
      setProfiles(preferences.profiles);
      const nextPhysical = nextDevices.filter((device) => !device.isVirtual);
      const lastProfile = preferences.profiles.find((profile) => profile.id === preferences.lastProfileId);
      const cameraPath = [nextEngine.selectedCamera, lastProfile?.cameraPath, nextPhysical[0]?.path]
        .find((path): path is string => Boolean(path && nextPhysical.some((device) => device.path === path))) ?? "";
      const deviceProfileId = preferences.activeProfileIds[cameraPath];
      const selectedProfile = preferences.profiles.find((profile) => profile.id === deviceProfileId)
        ?? (lastProfile?.cameraPath === cameraPath ? lastProfile : undefined);
      const fallbackModelId = nextModels.find((model) => model.id === nextSystem.activeModelId && model.available && model.compatible)?.id
        ?? nextModels.find((model) => model.active && model.available && model.compatible)?.id
        ?? nextModels.find((model) => model.available && model.compatible)?.id
        ?? "";
      setSelectedCamera(cameraPath);
      setActiveModelId(fallbackModelId);
      if (selectedProfile) applyProfile(selectedProfile, nextModels);
      else setActiveProfileId("");
      setEngine(nextEngine);
      if (nextEngine.state === "running" || nextEngine.state === "starting") {
        setPreviewState(nextEngine.state === "running" ? "active" : "connecting");
        setSegmentationState(nextEngine.state === "running" ? "ready" : "loading");
        if (selectedProfile) setActualFormat(`${selectedProfile.width}×${selectedProfile.height} · ${selectedProfile.fps} FPS`);
      } else {
        setPreviewState(nextEngine.state === "error" ? "error" : "idle");
        setSegmentationState("idle");
      }
      setCommand(nextCommand);
      preferencesReadyRef.current = true;
    } finally {
      setBusy(false);
    }
  }

  useEffect(() => {
    void refresh();
    const refreshTimer = window.setInterval(() => void refreshDevices(), 5000);
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let unlistenEngine: (() => void) | undefined;
    let unlistenVisibility: (() => void) | undefined;
    if ("__TAURI_INTERNALS__" in window) {
      void listen<NativePreviewFrame>("native-preview-frame", ({ payload }) => {
        if (!disposed && previewImageRef.current) {
          previewImageRef.current.src = payload.dataUrl;
        }
      }).then((stopListening) => {
        if (disposed) stopListening();
        else unlisten = stopListening;
      });
      void listen<EngineStatus>("engine-status-changed", ({ payload }) => {
        if (disposed) return;
        setEngine(payload);
        const active = payload.state === "running";
        setPreviewState(active ? "active" : payload.state === "starting" ? "connecting" : payload.state === "error" ? "error" : "idle");
        setSegmentationState(active ? "ready" : payload.state === "starting" ? "loading" : "idle");
        if (!active && previewImageRef.current) previewImageRef.current.removeAttribute("src");
      }).then((stopListening) => {
        if (disposed) stopListening();
        else unlistenEngine = stopListening;
      });
      void listen<boolean>("gui-visibility-changed", ({ payload }) => {
        if (!payload && previewImageRef.current) previewImageRef.current.removeAttribute("src");
      }).then((stopListening) => {
        if (disposed) stopListening();
        else unlistenVisibility = stopListening;
      });
    }

    return () => {
      disposed = true;
      unlisten?.();
      unlistenEngine?.();
      unlistenVisibility?.();
      window.clearInterval(refreshTimer);
      segmentationRunRef.current += 1;
    };
  }, []);

  function stopProcessing() {
    segmentationRunRef.current += 1;
    setSegmentationState("idle");
    setSegmentationProgress("");
    setSegmentationError("");
  }

  function releaseCurrentPreview() {
    stopProcessing();
    if (previewImageRef.current) previewImageRef.current.removeAttribute("src");
  }

  async function startPreview() {
    const selected = physicalCameras.find((device) => device.path === selectedCamera);
    if (!selected) return;
    releaseCurrentPreview();
    setPreviewState("connecting");
    setPreviewError("");
    setActualFormat("");

    try {
      const [width, height] = resolution.split("x").map(Number);
      const requestedFps = Number(targetFps);
      await persistCurrentProfile();
      await setProcessingOptions({
        mode: backgroundMode,
        color: backgroundColor,
        blurStrength,
        detectionSensitivity,
        edgeSoftness,
        temporalSmoothing,
        brightness,
        contrast,
        backgroundId: selectedBackgroundId || null,
        mirrorCamera,
        mirrorBackground,
        prioritizeFrameRate,
      });
      const nativeEngine = await startEngine(selected.path, width, height, requestedFps, activeModelId || null);
      setEngine(nativeEngine);
      const pixelFormats = selectedPixelFormats.length > 0 ? ` · ${selectedPixelFormats.join(" / ")}` : "";
      setActualFormat(`${width}×${height} · ${requestedFps} FPS${pixelFormats}`);
      setPreviewState("active");
      setSegmentationState("ready");
      setSegmentationProgress("");
      setSegmentationError("");
    } catch (error) {
      releaseCurrentPreview();
      void stopEngine().catch(() => undefined);
      const message = cameraErrorMessage(error);
      setPreviewState("error");
      setPreviewError(message);
      setEngine((current) => ({ ...current, state: "error", fps: 0, message }));
    }
  }

  async function stopPreview() {
    releaseCurrentPreview();
    setPreviewState("idle");
    setPreviewError("");
    setActualFormat("");
    setEngine(await stopEngine());
  }

  async function togglePreview() {
    if (previewState === "active") await stopPreview();
    else await startPreview();
  }

  async function changeModel(modelId: string) {
    if (!modelId || modelId === activeModelId) return;
    setModelSwitching(true);
    setModelError("");
    try {
      const selected = await selectModel(modelId);
      setActiveModelId(selected.id);
      setModels(await listModels());
      setEngine((current) => ({ ...current, message: previewActive ? "Modelo cambiado en vivo" : current.message }));
    } catch (error) {
      setModelError(error instanceof Error ? error.message : "No se pudo cambiar el modelo.");
    } finally {
      setModelSwitching(false);
    }
  }

  async function downloadAvailableModel(model: ModelDescriptor) {
    const accepted = window.confirm(
      `${model.name} se distribuye bajo licencia ${model.license}.\n\n` +
      `Fuente: ${model.source}\n\n¿Aceptas la licencia y deseas descargar ${(model.sizeBytes / 1024 / 1024).toFixed(1)} MB?`,
    );
    if (!accepted) return;
    setModelDownloading(true);
    setModelError("");
    try {
      const downloaded = await downloadModel(model.id);
      if (previewActive) await selectModel(downloaded.id);
      const nextModels = await listModels();
      setModels(nextModels);
      setActiveModelId(downloaded.id);
      setSystem(await getSystemStatus());
    } catch (error) {
      setModelError(error instanceof Error ? error.message : "No se pudo descargar el modelo.");
    } finally {
      setModelDownloading(false);
    }
  }

  async function importBackground(file: File | undefined) {
    if (!file) return;
    setBackgroundImporting(true);
    setBackgroundError("");
    try {
      const imported = await saveBackgroundImage(file);
      setBackgrounds((current) => [imported, ...current.filter((item) => item.id !== imported.id)]);
      setSelectedBackgroundId(imported.id);
      setBackgroundMode("image");
    } catch (error) {
      setBackgroundError(error instanceof Error ? error.message : "No se pudo importar la imagen.");
    } finally {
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
      if (selectedBackgroundId === background.id) {
        setSelectedBackgroundId(remaining[0]?.id ?? "");
        if (remaining.length === 0) setBackgroundMode("blur");
      }
    } catch (error) {
      setBackgroundError(error instanceof Error ? error.message : "No se pudo eliminar la imagen.");
    } finally {
      setBackgroundDeletingId("");
    }
  }

  function changeCamera(cameraPath: string) {
    setSelectedCamera(cameraPath);
    const preferred = profiles.find((profile) => profile.id === activeProfileId && profile.cameraPath === cameraPath)
      ?? profiles.find((profile) => profile.cameraPath === cameraPath);
    if (preferred) applyProfile(preferred);
    else setActiveProfileId("");
  }

  function changeProfile(profileId: string) {
    const profile = profiles.find((item) => item.id === profileId);
    if (profile) applyProfile(profile);
  }

  async function createProfile() {
    if (!selectedCamera || !activeModelId) return;
    const name = window.prompt("Nombre del nuevo perfil", "Reunión");
    if (!name?.trim()) return;
    setProfileSaving(true);
    setProfileError("");
    try {
      const store = await saveProfile(currentProfile("", name));
      setProfiles(store.profiles);
      setActiveProfileId(store.lastProfileId ?? "");
    } catch (error) {
      setProfileError(error instanceof Error ? error.message : "No se pudo crear el perfil.");
    } finally {
      setProfileSaving(false);
    }
  }

  async function removeProfile() {
    const profile = profiles.find((item) => item.id === activeProfileId);
    if (!profile || !window.confirm(`¿Eliminar el perfil “${profile.name}”?`)) return;
    setProfileSaving(true);
    setProfileError("");
    try {
      const store = await deleteProfile(profile.id);
      setProfiles(store.profiles);
      const fallbackId = store.activeProfileIds[selectedCamera];
      const fallback = store.profiles.find((item) => item.id === fallbackId)
        ?? store.profiles.find((item) => item.cameraPath === selectedCamera);
      if (fallback) applyProfile(fallback);
      else setActiveProfileId("");
    } catch (error) {
      setProfileError(error instanceof Error ? error.message : "No se pudo eliminar el perfil.");
    } finally {
      setProfileSaving(false);
    }
  }

  const ready = Boolean(selectedCamera && system.v4l2loopbackLoaded && system.modelAvailable);
  const previewActive = previewState === "active";
  const controlsLocked = previewState === "active" || previewState === "connecting";
  const transparency = previewActive && segmentationState === "ready" && backgroundMode === "transparent";
  const deviceProfiles = profiles.filter((profile) => profile.cameraPath === selectedCamera);
  const hasAvailableModel = models.some((model) => model.available && model.compatible);
  const downloadableModel = hasAvailableModel
    ? undefined
    : models.find((model) => !model.available && model.compatible);

  return (
    <main className="app-shell">
      <section className="workspace">
        <header className="topbar" data-tauri-drag-region>
          <div className="title-lockup" data-tauri-drag-region>
            <div className="mini-brand">
              <img src="/brand/maski-simbolo.png" alt="" aria-hidden="true" />
            </div>
            <div>
              <p className="eyebrow">MASKI</p>
              <h1>Fondo virtual con IA para tu cámara.</h1>
            </div>
          </div>
          <div className="topbar-actions">
            <button className="icon-button" onClick={() => void refresh()} disabled={busy} title="Actualizar todo" aria-label="Actualizar todo">
              <RefreshCw size={18} className={busy ? "spin" : ""} />
            </button>
            <WindowControls />
          </div>
        </header>

        <div className="quick-settings">
          <section className="setup-card profile-section">
            <div className="section-title">
              <WandSparkles size={18} /><h2>Perfil</h2>
              <span className="autosave-state">{profileSaving ? "Guardando…" : "Guardado automático"}</span>
            </div>
            <div className="profile-row">
              <select value={activeProfileId} onChange={(event) => changeProfile(event.target.value)} disabled={profileSaving || deviceProfiles.length === 0}>
                {deviceProfiles.length === 0 && <option value="">Se creará un perfil para esta cámara</option>}
                {deviceProfiles.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
              </select>
              <button className="field-refresh" onClick={() => void createProfile()} disabled={!selectedCamera || profileSaving} title="Crear perfil" aria-label="Crear perfil"><Plus size={14} /></button>
              <button className="field-refresh danger-icon" onClick={() => void removeProfile()} disabled={!activeProfileId || profileSaving} title="Eliminar perfil" aria-label="Eliminar perfil"><Trash2 size={14} /></button>
            </div>
            <small className="field-help">Todos los cambios de esta cámara se guardan en el perfil.</small>
            {profileError && <small className="field-error">{profileError}</small>}
          </section>

          <section className="setup-card camera-section">
            <div className="section-title"><Camera size={18} /><h2>Cámara</h2></div>
            <div className="camera-setup-grid">
              <div className="field-group camera-device-field">
                <div className="field-header">
                  <span>Dispositivo de entrada</span>
                  <button className="field-refresh" onClick={() => void refreshDevices(true)} disabled={devicesBusy} title="Actualizar cámaras" aria-label="Actualizar cámaras">
                    <RefreshCw size={14} className={devicesBusy ? "spin" : ""} />
                  </button>
                </div>
                <select value={selectedCamera} onChange={(event) => changeCamera(event.target.value)} disabled={controlsLocked}>
                  {physicalCameras.length === 0 && <option value="">No se encontraron cámaras</option>}
                  {physicalCameras.map((device) => <option value={device.path} key={device.path}>{device.name} · {device.path}</option>)}
                </select>
              </div>
              <label>Resolución
                <select value={resolution} onChange={(event) => setResolution(event.target.value)} disabled={controlsLocked || formatsBusy}>
                  {resolutionOptions.map((value) => <option value={value} key={value}>{value.replace("x", "×")}</option>)}
                </select>
              </label>
              <label>FPS
                <select value={targetFps} onChange={(event) => setTargetFps(event.target.value)} disabled={controlsLocked || formatsBusy}>
                  {frameRateOptions.map((fps) => <option value={fps} key={fps}>{fps}</option>)}
                </select>
              </label>
              <div className="camera-toggles">
                <button
                  type="button"
                  className={mirrorCamera ? "mirror-button compact active" : "mirror-button compact"}
                  onClick={() => setMirrorCamera((value) => !value)}
                  aria-pressed={mirrorCamera}
                >
                  <FlipHorizontal2 size={17} />
                  <span><strong>Espejar</strong><small>Cámara</small></span>
                  <b>{mirrorCamera ? "Sí" : "No"}</b>
                </button>
                <button
                  type="button"
                  className={prioritizeFrameRate ? "mirror-button compact active" : "mirror-button compact"}
                  onClick={() => setPrioritizeFrameRate((value) => !value)}
                  aria-pressed={prioritizeFrameRate}
                  title="Fija la exposición para que la cámara no baje los FPS con poca luz. La imagen puede verse más oscura: compénsala con el brillo."
                >
                  <Gauge size={17} />
                  <span><strong>Fluidez</strong><small>Prioriza FPS</small></span>
                  <b>{prioritizeFrameRate ? "Sí" : "No"}</b>
                </button>
              </div>
            </div>
            <small className={formatsError ? "field-error camera-format-status" : "field-help camera-format-status"}>
              {formatsBusy
                ? "Consultando formatos V4L2…"
                : formatsError || (selectedPixelFormats.length > 0 ? `Formatos disponibles: ${selectedPixelFormats.join(" / ")}` : "Selecciona un modo de captura.")}
            </small>
            <div className="camera-tone-controls" aria-label="Ajustes de imagen de la cámara">
              <label className="control-slider">
                <span className="range-header"><span>Brillo de cámara</span><output>{brightness}%</output></span>
                <input type="range" min="50" max="150" step="5" value={brightness} onChange={(event) => setBrightness(Number(event.target.value))} />
              </label>
              <label className="control-slider">
                <span className="range-header"><span>Contraste de cámara</span><output>{contrast}%</output></span>
                <input type="range" min="50" max="150" step="5" value={contrast} onChange={(event) => setContrast(Number(event.target.value))} />
              </label>
            </div>
            <small className="camera-tone-help">Se aplican a la señal de la cámara antes de componer el fondo.</small>
          </section>
        </div>

        <div className="content-grid">
          <div className="preview-column">
            <section className="preview-card">
            <div
              className={`preview-stage ${transparency ? "show-transparency" : ""}`}
            >
              <img ref={previewImageRef} className={previewActive ? "effect-preview is-active" : "effect-preview"} alt="Vista previa procesada" />
              <div className={previewActive ? "preview-placeholder is-hidden" : "preview-placeholder"}>
                <div className="preview-glow" />
                <div className="person-placeholder"><div className="head" /><div className="body" /></div>
              </div>
              <div className="preview-badge">
                <span className={previewActive ? "live-dot" : "idle-dot"} />
                {segmentationState === "ready" ? "EFECTOS NATIVOS ACTIVOS" : previewActive ? "CÁMARA CONECTADA" : "VISTA PREVIA"}
              </div>
              {previewState === "connecting" && (
                <div className="preview-connecting"><RefreshCw className="spin" size={24} /> Conectando cámara…</div>
              )}
              {previewActive && segmentationState === "loading" && (
                <div className="preview-connecting"><RefreshCw className="spin" size={24} /> {segmentationProgress || "Cargando RVM y detectando fondo…"}</div>
              )}
              {previewError || segmentationError ? (
                <div className="preview-message is-error"><CircleAlert size={18} />{previewError || segmentationError}</div>
              ) : !system.modelAvailable ? (
                <div className="preview-message"><CircleAlert size={18} />Falta el modelo ONNX. La cámara funcionará sin efectos.</div>
              ) : null}
            </div>

            <div className="preview-toolbar">
              <div>
                <strong>{engine.message}</strong>
                <span>
                  {actualFormat || `${engine.backend} · ${engine.fps || 0} FPS`}
                  {segmentationState === "ready" && " · IA nativa → cámara virtual"}
                </span>
                {previewActive && (
                  <span title={`p95 (ms): ${formatLatency(engine.latency, "p95Ms")}`}>
                    {engine.fps || 0} FPS · p50 (ms): {formatLatency(engine.latency, "p50Ms")}
                  </span>
                )}
                {previewActive && <span className="background-service-note">Puedes cerrar esta ventana; Maski seguirá activo desde el tray.</span>}
              </div>
              <button
                className={`primary-button ${previewActive ? "danger" : ""}`}
                onClick={() => void togglePreview()}
                disabled={!selectedCamera || previewState === "connecting"}
              >
                {previewActive ? <Square size={17} /> : <Play size={17} />}
                {previewState === "connecting" ? "Conectando…" : previewActive ? "Detener cámara" : "Iniciar cámara"}
              </button>
            </div>
            </section>

          </div>

          <aside className="control-panel">
            <section className="panel-section tuning-panel">
              <div className="section-title"><Cpu size={18} /><h2>Modelo y recorte</h2></div>
              <div className="tuning-grid">
                <div className="field-group model-selector">
                  <div className="field-header">
                    <span>Modelo de segmentación</span>
                    <span className={modelSwitching ? "model-state switching" : "model-state"}>
                      {modelSwitching ? "Cargando…" : "Cambio en vivo"}
                    </span>
                  </div>
                  <select value={activeModelId} onChange={(event) => void changeModel(event.target.value)} disabled={modelSwitching}>
                    {models.length === 0 && <option value="">Sin modelos registrados</option>}
                    {models.length > 0 && !models.some((model) => model.available && model.compatible) && (
                      <option value="">Descarga un modelo para comenzar</option>
                    )}
                    {models.map((model) => (
                      <option key={model.id} value={model.id} disabled={!model.available || !model.compatible}>
                        {model.name}{!model.available ? " · no descargado" : !model.compatible ? " · requiere CUDA" : ""}
                      </option>
                    ))}
                  </select>
                  <small className="field-help">
                    {models.find((model) => model.id === activeModelId)?.unavailableReason
                      ?? models.find((model) => model.id === activeModelId)?.recommendedFor
                      ?? "Descarga un modelo compatible para activar los efectos."}
                  </small>
                  {modelError && <small className="field-error">{modelError}</small>}
                  {downloadableModel && (
                    <button
                      className="secondary-button model-download"
                      onClick={() => void downloadAvailableModel(downloadableModel)}
                      disabled={modelDownloading || modelSwitching}
                    >
                      {modelDownloading ? <RefreshCw className="spin" size={15} /> : <Download size={15} />}
                      {modelDownloading
                        ? "Descargando y verificando…"
                        : `Descargar ${downloadableModel.name} · ${(downloadableModel.sizeBytes / 1024 / 1024).toFixed(1)} MB`}
                    </button>
                  )}
                </div>

                <label className="control-slider">
                  <span className="range-header"><span>Sensibilidad de la persona</span><output>{detectionSensitivity}%</output></span>
                  <input type="range" min="0" max="100" step="5" value={detectionSensitivity} onChange={(event) => setDetectionSensitivity(Number(event.target.value))} />
                  <small>Bájalo si incluye objetos; súbelo si elimina cabello, manos o ropa.</small>
                </label>

                <label className="control-slider">
                  <span className="range-header"><span>Suavizado del borde</span><output>{edgeSoftness}%</output></span>
                  <input type="range" min="0" max="100" step="5" value={edgeSoftness} onChange={(event) => setEdgeSoftness(Number(event.target.value))} />
                  <small>Añade una transición gradual para evitar un corte duro.</small>
                </label>

                <label className="control-slider">
                  <span className="range-header"><span>Suavizado temporal</span><output>{temporalSmoothing}%</output></span>
                  <input type="range" min="0" max="100" step="5" value={temporalSmoothing} onChange={(event) => setTemporalSmoothing(Number(event.target.value))} />
                  <small>Reduce el parpadeo entre frames; valores altos reaccionan más lentamente al movimiento.</small>
                </label>

              </div>
            </section>

            <section className="panel-section">
              <div className="section-title"><WandSparkles size={18} /><h2>Fondo</h2></div>
              <div className="mode-grid">
                {[
                  { id: "transparent", name: "Recorte" },
                  { id: "blur", name: "Desenfoque" },
                  { id: "color", name: "Color" },
                  { id: "image", name: "Imagen" },
                ].map((mode) => (
                  <button key={mode.id} className={backgroundMode === mode.id ? "mode active" : "mode"} onClick={() => setBackgroundMode(mode.id as BackgroundMode)}>
                    <span className={`mode-preview ${mode.id}`} />{mode.name}
                  </button>
                ))}
              </div>

              <button
                type="button"
                className={mirrorBackground ? "mirror-button active" : "mirror-button"}
                onClick={() => setMirrorBackground((value) => !value)}
                disabled={backgroundMode !== "image"}
                aria-pressed={mirrorBackground}
                title={backgroundMode === "image" ? "Invertir la imagen de fondo" : "Disponible al seleccionar Imagen"}
              >
                <FlipHorizontal2 size={17} />
                <span><strong>Espejar fondo</strong><small>Invierte sólo la imagen importada.</small></span>
                <b>{mirrorBackground ? "Sí" : "No"}</b>
              </button>

              {backgroundMode === "color" && (
                <label>Color del fondo
                  <input className="color-picker" type="color" value={backgroundColor} onChange={(event) => setBackgroundColor(event.target.value)} />
                </label>
              )}

              {backgroundMode === "blur" && (
                <label className="control-slider">
                  <span className="range-header"><span>Intensidad del desenfoque</span><output>{blurStrength}%</output></span>
                  <input type="range" min="0" max="100" step="5" value={blurStrength} onChange={(event) => setBlurStrength(Number(event.target.value))} />
                  <small>Controla únicamente el fondo; la persona permanece nítida.</small>
                </label>
              )}

              {backgroundMode === "image" && (
                <div className="background-library">
                  <input ref={fileInputRef} type="file" accept="image/png,image/jpeg,image/webp" hidden onChange={(event) => void importBackground(event.target.files?.[0])} />
                  <button className="secondary-button" onClick={() => fileInputRef.current?.click()} disabled={backgroundImporting}>
                    {backgroundImporting ? <RefreshCw className="spin" size={15} /> : <ImagePlus size={15} />}
                    {backgroundImporting ? "Copiando…" : "Importar imagen local"}
                  </button>
                  {backgrounds.length > 0 ? (
                    <div className="background-grid">
                      {backgrounds.map((background) => (
                        <div className="background-tile" key={background.id}>
                          <button
                            className={selectedBackgroundId === background.id ? "background-item active" : "background-item"}
                            onClick={() => setSelectedBackgroundId(background.id)}
                            title={background.name}
                          >
                            <img src={background.dataUrl} alt={background.name} />
                          </button>
                          <button
                            className="background-delete"
                            onClick={() => void removeBackground(background)}
                            disabled={backgroundDeletingId === background.id}
                            title={`Eliminar ${background.name}`}
                            aria-label={`Eliminar ${background.name}`}
                          >
                            {backgroundDeletingId === background.id
                              ? <RefreshCw className="spin" size={12} />
                              : <Trash2 size={12} />}
                          </button>
                        </div>
                      ))}
                    </div>
                  ) : <small className="empty-library">Importa una imagen; Maski guardará una copia interna.</small>}
                  {backgroundError && <small className="field-error">{backgroundError}</small>}
                </div>
              )}

            </section>
          </aside>
        </div>

        <footer className="system-footer">
          <div className="system-footer-title"><Cpu size={17} /><strong>Sistema</strong></div>
          <div className="system-footer-statuses">
            <div className="compact-status"><span>CUDA / ONNX</span><StatusPill active={system.cudaAvailable} activeLabel="Disponible" inactiveLabel="CPU" /></div>
            <div className="compact-status"><span>v4l2loopback</span><StatusPill active={system.v4l2loopbackLoaded} activeLabel="Cargado" inactiveLabel="Pendiente" /></div>
            <div className="compact-status"><span>Modelo ONNX</span><StatusPill active={system.modelAvailable} activeLabel="Listo" inactiveLabel="Falta modelo" /></div>
            <div className="compact-status"><span>Segmentación</span><StatusPill active={segmentationState === "ready"} activeLabel="Activa" inactiveLabel={segmentationState === "loading" ? "Cargando" : "Detenida"} /></div>
            <div className="compact-status"><span>Webcam</span><StatusPill active={engine.cameraConnected} activeLabel="Conectada" inactiveLabel={engine.state === "running" ? "Reconectando" : "Inactiva"} /></div>
            <div className="compact-status"><span>Consumidor</span><StatusPill active={engine.consumerConnected} activeLabel="Conectado" inactiveLabel="En espera" /></div>
          </div>
          {ready && <div className="ready-message compact"><CheckCircle2 size={16} /> Entorno preparado</div>}
          {!system.v4l2loopbackLoaded && <div className="system-command"><code>{command}</code></div>}
        </footer>
      </section>
    </main>
  );
}

export default App;
