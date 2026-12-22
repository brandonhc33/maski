import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { applyProfileSource, downloadModel, errorMessage, exportDiagnostics, getRecentErrors, getEngineStatus, getPreferences, getSystemStatus, getVeadotubeExpressions, listBackgroundImages, listModels, listVideoDevices, listVideoFormats, nextPreviewFrame, selectModel, setProcessingOptions, setSource, setVeadotubeExpression, startEngine, stopEngine, setStandby, virtualCameraCommand } from "../lib/api";
import type { CameraProfile, EngineStatus, ModelDescriptor, ModelDownloadProgress, PreferencesStore, SourceKind, SystemStatus, VeadotubeExpressions, VideoDevice, VideoFormat } from "../lib/types";
import type { BackgroundLibraries } from "./useBackgrounds";
import type { ProfilesController } from "./useProfiles";

const initialSystem: SystemStatus = { platform: "Detectando…", v4l2loopbackLoaded: false, virtualCameraDevice: null, virtualCameraExclusiveCaps: null, cudaAvailable: false, modelAvailable: false, modelPath: "models/model.onnx", activeModelId: null };
const initialEngine: EngineStatus = {
  state: "idle", source: "camera", standby: false, selectedCamera: null, virtualCamera: null, idleOutput: false, cameraConnected: false, consumerConnected: false, fps: 0,
  latency: { capture: null, decode: null, preprocess: null, inference: null, postprocess: null, compose: null, convert: null, write: null },
  backend: "NoopSegmenter", message: "Motor detenido",
};
const initialExpressions: VeadotubeExpressions = { connected: false, message: "", groups: [] };
const fallbackResolutions = ["1280x720", "1920x1080", "640x480"];
const fallbackFrameRates = [30, 60, 24];

export function useEngine(profiles: ProfilesController, library: { initialize: (libraries: BackgroundLibraries) => void; fail: (message: string) => void }) {
  const { camera, options, initialize: initializeProfiles, followTrayProfile, reconcileBackgrounds, updateCamera, updateOptions, reconcileDevices, appliedProfile } = profiles;
  const { initialize: initializeBackgrounds, fail: failBackgrounds } = library;
  const [system, setSystem] = useState(initialSystem);
  const [engine, setEngine] = useState(initialEngine);
  const [devices, setDevices] = useState<VideoDevice[]>([]);
  const [videoFormats, setVideoFormats] = useState<VideoFormat[]>([]);
  const [formatsBusy, setFormatsBusy] = useState(false);
  const [formatsError, setFormatsError] = useState("");
  const [command, setCommand] = useState("");
  const [busy, setBusy] = useState(false);
  const [devicesBusy, setDevicesBusy] = useState(false);
  const [operationBusy, setOperationBusy] = useState(false);
  const [previewError, setPreviewError] = useState("");
  const [windowVisible, setWindowVisible] = useState(true);
  // Modo con el que se inició; el formato de píxel sólo cuenta con la webcam.
  const [startedFormat, setStartedFormat] = useState<{ mode: string; pixelFormats: string[] } | null>(null);
  const [models, setModels] = useState<ModelDescriptor[]>([]);
  const [modelSwitching, setModelSwitching] = useState(false);
  const [modelDownloading, setModelDownloading] = useState(false);
  const [modelError, setModelError] = useState("");
  const [downloadProgress, setDownloadProgress] = useState<ModelDownloadProgress | null>(null);
  const [diagnosticsBusy, setDiagnosticsBusy] = useState(false);
  const [diagnosticsError, setDiagnosticsError] = useState("");
  const [diagnosticsPath, setDiagnosticsPath] = useState("");
  const [recentErrors, setRecentErrors] = useState<{ timestampMs: number; message: string }[]>([]);
  const [expressions, setExpressions] = useState(initialExpressions);
  const [expressionError, setExpressionError] = useState("");
  // Fuentes de perfil en curso: bloquean el selector como un cambio manual.
  const [profileSourcesPending, setProfileSourcesPending] = useState(0);
  // Un aviso posterior a la consulta es igual de reciente o más.
  const expressionEvents = useRef(0);
  const downloadingModelId = useRef("");
  const previewImageRef = useRef<HTMLImageElement>(null);
  const previewActive = engine.state === "running";
  const controlsLocked = previewActive || engine.state === "starting" || engine.state === "stopping" || operationBusy || modelSwitching;
  const physicalCameras = useMemo(() => devices.filter((device) => !device.isVirtual), [devices]);
  const resolutionOptions = useMemo(() => videoFormats.length === 0 ? fallbackResolutions
    : [...new Set(videoFormats.map((format) => `${format.width}x${format.height}`))], [videoFormats]);
  const frameRateOptions = useMemo(() => {
    if (videoFormats.length === 0) return fallbackFrameRates;
    const [width, height] = camera.resolution.split("x").map(Number);
    const rates = [...new Set(videoFormats.filter((format) => format.width === width && format.height === height).flatMap((format) => format.frameRates))];
    return rates.length === 0 ? fallbackFrameRates : rates.sort((a, b) => a === 30 ? -1 : b === 30 ? 1 : b - a);
  }, [camera.resolution, videoFormats]);
  const selectedPixelFormats = useMemo(() => {
    const [width, height] = camera.resolution.split("x").map(Number);
    return [...new Set(videoFormats.filter((format) => format.width === width && format.height === height
      && (format.frameRates.length === 0 || format.frameRates.includes(Number(camera.fps)))).map((format) => format.pixelFormat))];
  }, [camera.resolution, camera.fps, videoFormats]);

  const refreshDevices = useCallback(async (showIndicator = false) => {
    if (showIndicator) setDevicesBusy(true);
    try {
      const next = await listVideoDevices();
      setDevices(next);
      reconcileDevices(next);
    } catch (error) { setPreviewError(errorMessage(error, "No se pudieron consultar las cámaras.")); }
    finally { if (showIndicator) setDevicesBusy(false); }
  }, [reconcileDevices]);
  const refresh = useCallback(async () => {
    setBusy(true);
    // La primera apertura puede generar miniaturas de toda la biblioteca: no retrasa
    // cámaras, modelos ni perfiles, que quedan disponibles antes.
    const backgrounds = Promise.all([listBackgroundImages("background"), listBackgroundImages("standby")]);
    backgrounds.catch(() => undefined);
    const expressionEventsBefore = expressionEvents.current;
    try {
      const [nextSystem, nextDevices, nextEngine, nextCommand, nextModels, preferences, nextExpressions] = await Promise.all([
        getSystemStatus(), listVideoDevices(), getEngineStatus(), virtualCameraCommand(), listModels(), getPreferences(), getVeadotubeExpressions(),
      ]);
      setSystem(nextSystem);
      setDevices(nextDevices);
      setEngine(nextEngine);
      if (expressionEvents.current === expressionEventsBefore) setExpressions(nextExpressions);
      setCommand(nextCommand);
      setModels(nextModels);
      initializeProfiles(preferences, nextDevices, nextModels, nextSystem, nextEngine);
    } catch (error) { setPreviewError(errorMessage(error, "No se pudo actualizar el estado de Maski.")); }
    try {
      const [background, standby] = await backgrounds;
      initializeBackgrounds({ background, standby });
      reconcileBackgrounds(background);
    } catch (error) { failBackgrounds(errorMessage(error, "No se pudo abrir la biblioteca de fondos.")); }
    finally { setBusy(false); }
  }, [failBackgrounds, initializeBackgrounds, initializeProfiles, reconcileBackgrounds]);

  useEffect(() => { void refresh(); }, [refresh]);
  /** Sólo la cámara virtual y el modelo, para la guía de primer uso. */
  const refreshSystem = useCallback(async () => {
    try { setSystem(await getSystemStatus()); }
    catch { /* Se vuelve a consultar enseguida. */ }
  }, []);

  // Como al abrir Maski, pero sin volver a cambiar la fuente: ya la cambió Rust.
  const onTrayProfile = useEffectEvent((store: PreferencesStore) => followTrayProfile(store, models));
  useEffect(() => {
    if (!("__TAURI_INTERNALS__" in window)) return;
    let disposed = false;
    const stops: (() => void)[] = [];
    function track(promise: Promise<() => void>) {
      void promise.then((stop) => { if (disposed) stop(); else stops.push(stop); })
        .catch((error) => { if (!disposed) setPreviewError(String(error)); });
    }
    track(listen<VideoDevice[]>("video-devices-changed", ({ payload }) => {
      if (!disposed) { setDevices(payload); reconcileDevices(payload); }
    }));
    track(listen<string>("video-device-watch-error", ({ payload }) => {
      if (!disposed) setPreviewError(payload);
    }));
    track(listen<ModelDownloadProgress>("model-download-progress", ({ payload }) => {
      if (!disposed && payload.modelId === downloadingModelId.current) setDownloadProgress(payload);
    }));
    track(listen<EngineStatus>("engine-status-changed", ({ payload }) => {
      if (!disposed) setEngine(payload);
    }));
    track(listen<PreferencesStore>("profile-selected", ({ payload }) => {
      if (!disposed) onTrayProfile(payload);
    }));
    track(listen<VeadotubeExpressions>("veadotube-expressions-changed", ({ payload }) => {
      if (disposed) return;
      expressionEvents.current += 1;
      setExpressions(payload);
    }));
    track(listen<boolean>("gui-visibility-changed", ({ payload }) => {
      if (!disposed) setWindowVisible(payload);
    }));
    return () => { disposed = true; stops.forEach((stop) => stop()); };
  }, [reconcileDevices]);

  // La ventana pide cada frame cuando ya mostró el anterior: sin ventana a la
  // vista no se pide ninguno y Rust no los codifica.
  useEffect(() => {
    const image = previewImageRef.current;
    if (!("__TAURI_INTERNALS__" in window) || !previewActive || !windowVisible || !image) return;
    const target = image;
    let stopped = false;
    let shown = "";
    async function run() {
      while (!stopped) {
        let source = "";
        try {
          const jpeg = await nextPreviewFrame();
          if (stopped || !jpeg.byteLength) continue;
          source = URL.createObjectURL(new Blob([jpeg], { type: "image/jpeg" }));
          const next = new Image();
          next.src = source;
          // Se cambia ya decodificado: la imagen anterior no parpadea.
          await next.decode();
          if (stopped) { URL.revokeObjectURL(source); continue; }
          target.src = source;
          if (shown) URL.revokeObjectURL(shown);
          shown = source;
        } catch {
          // Un frame incompleto conserva la última vista válida.
          if (source) URL.revokeObjectURL(source);
          await new Promise((resolve) => window.setTimeout(resolve, 200));
        }
      }
    }
    void run();
    return () => {
      stopped = true;
      target.removeAttribute("src");
      if (shown) URL.revokeObjectURL(shown);
    };
  }, [previewActive, windowVisible]);

  // La consulta depende del dispositivo; al terminar valida la selección actual.
  const onFormats = useEffectEvent((formats: VideoFormat[]) => {
    const resolutions = [...new Set(formats.map((format) => `${format.width}x${format.height}`))];
    if (resolutions.length && !resolutions.includes(camera.resolution)) {
      updateCamera({ resolution: resolutions.includes("1280x720") ? "1280x720" : resolutions[0] });
    }
  });
  useEffect(() => {
    let cancelled = false;
    setVideoFormats([]);
    setFormatsError("");
    if (!camera.cameraPath) { setFormatsBusy(false); return; }
    setFormatsBusy(true);
    void listVideoFormats(camera.cameraPath).then((formats) => {
      if (cancelled) return;
      setVideoFormats(formats);
      onFormats(formats);
      if (!formats.length) setFormatsError("La cámara no anunció modos discretos; se usarán opciones compatibles habituales.");
    }).catch((error) => { if (!cancelled) setFormatsError(String(error)); })
      .finally(() => { if (!cancelled) setFormatsBusy(false); });
    return () => { cancelled = true; };
  }, [camera.cameraPath]);
  useEffect(() => {
    if (videoFormats.length && !frameRateOptions.includes(Number(camera.fps))) {
      updateCamera({ fps: String(frameRateOptions.includes(30) ? 30 : frameRateOptions[0]) });
    }
  }, [videoFormats, frameRateOptions, camera.fps, updateCamera]);

  // Aplicar un perfil cambia de fuente en caliente y deja su expresión
  // pendiente en Rust hasta la primera lista de estados de veadotube.
  const onProfileApplied = useEffectEvent(async (profile: CameraProfile) => {
    setProfileSourcesPending((count) => count + 1);
    try {
      setEngine(await applyProfileSource(profile.source, camera.cameraPath, camera.modelId || null, profile.expression));
      setExpressionError("");
    } catch (error) { setPreviewError(errorMessage(error, "No se pudo cambiar a la fuente del perfil.")); }
    finally { setProfileSourcesPending((count) => count - 1); }
  });
  useEffect(() => {
    if (appliedProfile) void onProfileApplied(appliedProfile.profile);
  }, [appliedProfile]);
  // El perfil guarda la fuente en uso, también la elegida en la bandeja. No
  // mientras se aplica la de un perfil (otro anterior pasaría por en medio)
  // ni si el cambio falló: entonces conserva la suya.
  const adoptedSource = useRef<SourceKind>(initialEngine.source);
  useEffect(() => {
    if (profileSourcesPending > 0 || engine.source === adoptedSource.current) return;
    if (engine.source !== "camera" && engine.source !== "veadotube") return;
    adoptedSource.current = engine.source;
    updateOptions({ source: engine.source });
  }, [engine.source, profileSourcesPending, updateOptions]);

  async function togglePreview() {
    setOperationBusy(true);
    setPreviewError("");
    try {
      if (previewActive) {
        setEngine(await stopEngine());
        setStartedFormat(null);
        previewImageRef.current?.removeAttribute("src");
      } else {
        // Con veadotube no hace falta webcam; sin ella tampoco hay perfil que guardar.
        if (!camera.cameraPath && engine.source !== "veadotube") return;
        const [width, height] = camera.resolution.split("x").map(Number);
        await profiles.persistCurrentProfile(physicalCameras);
        await setProcessingOptions(options);
        setEngine(await startEngine(camera.cameraPath, width, height, Number(camera.fps), camera.modelId || null));
        setStartedFormat({ mode: `${width}×${height} · ${camera.fps} FPS`, pixelFormats: selectedPixelFormats });
      }
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      setPreviewError(message);
      if (!previewActive) {
        void stopEngine().catch(() => undefined);
        setEngine((current) => ({ ...current, state: "error", fps: 0, message }));
        previewImageRef.current?.removeAttribute("src");
      }
    } finally { setOperationBusy(false); }
  }
  async function toggleStandby() {
    if (!previewActive || operationBusy) return;
    setOperationBusy(true);
    setPreviewError("");
    try {
      setEngine(await setStandby(!engine.standby));
    } catch (error) { setPreviewError(errorMessage(error, "No se pudo cambiar el modo de espera.")); }
    finally { setOperationBusy(false); }
  }
  async function changeSource(source: SourceKind) {
    if (source === engine.source || operationBusy) return;
    setOperationBusy(true);
    setPreviewError("");
    try {
      // En marcha, Rust carga el modelo antes de volver a la cámara.
      // Las expresiones llegan por evento: el cliente de veadotube avisa al
      // arrancar y Rust, al soltarlo.
      setEngine(await setSource(source, camera.cameraPath, camera.modelId || null));
      setExpressionError("");
    } catch (error) { setPreviewError(errorMessage(error, "No se pudo cambiar de fuente.")); }
    finally { setOperationBusy(false); }
  }
  async function changeExpression(group: string, expression: string) {
    setExpressionError("");
    try {
      await setVeadotubeExpression(group, expression);
      // La preferida del perfil es la última elegida aquí, no las de veadotube.
      updateOptions({ expression: { group, expression } });
    } catch (error) { setExpressionError(errorMessage(error, "No se pudo cambiar la expresión.")); }
  }
  async function changeModel(modelId: string) {
    if (!modelId || modelId === camera.modelId) return;
    // Elegir un modelo sin descargar pide aceptar su licencia y lo descarga.
    const model = models.find((item) => item.id === modelId);
    if (model && !model.available) {
      await downloadAvailableModel(model);
      return;
    }
    setModelSwitching(true);
    setModelError("");
    try {
      const selected = await selectModel(modelId);
      updateCamera({ modelId: selected.id });
      setModels(await listModels());
      setSystem(await getSystemStatus());
    } catch (error) { setModelError(errorMessage(error, "No se pudo cambiar el modelo.")); }
    finally { setModelSwitching(false); }
  }
  async function downloadAvailableModel(model: ModelDescriptor) {
    if (!window.confirm(`${model.name} se distribuye bajo licencia ${model.license}.\n\nFuente: ${model.source}\n\n¿Aceptas la licencia y deseas descargar ${(model.sizeBytes / 1024 / 1024).toFixed(1)} MB?`)) return;
    setModelDownloading(true);
    setDownloadProgress(null);
    downloadingModelId.current = model.id;
    setModelError("");
    try {
      const downloaded = await downloadModel(model.id);
      if ((await getEngineStatus()).state === "running") await selectModel(downloaded.id);
      updateCamera({ modelId: downloaded.id });
      setModels(await listModels());
      setSystem(await getSystemStatus());
    } catch (error) { setModelError(errorMessage(error, "No se pudo descargar el modelo.")); }
    finally { setModelDownloading(false); downloadingModelId.current = ""; }
  }
  async function refreshErrors() {
    try { setRecentErrors(await getRecentErrors()); }
    catch (error) { setDiagnosticsError(String(error)); }
  }
  async function saveDiagnostics() {
    setDiagnosticsBusy(true);
    setDiagnosticsError("");
    try {
      setDiagnosticsPath(await exportDiagnostics());
    } catch (error) { setDiagnosticsError(String(error)); }
    finally { setDiagnosticsBusy(false); }
  }
  const actualFormat = startedFormat ? `${startedFormat.mode}${engine.source === "camera" && startedFormat.pixelFormats.length ? ` · ${startedFormat.pixelFormats.join(" / ")}` : ""}` : "";
  const downloadableModel = models.some((model) => model.available && model.compatible)
    ? undefined : models.find((model) => !model.available && model.compatible);
  return { system, systemReady: system !== initialSystem, refreshSystem, engine, command, busy, devicesBusy, operationBusy, previewError, actualFormat, models, modelSwitching, modelDownloading, modelError, downloadProgress, diagnosticsBusy, diagnosticsError, diagnosticsPath, saveDiagnostics, recentErrors, refreshErrors,
    previewImageRef, previewActive, controlsLocked, physicalCameras, resolutionOptions, frameRateOptions, selectedPixelFormats, formatsBusy, formatsError,
    expressions, expressionError, changeExpression, sourceSwitching: profileSourcesPending > 0,
    refresh, refreshDevices, togglePreview, toggleStandby, changeSource, changeModel, downloadAvailableModel, downloadableModel };
}
export type EngineController = ReturnType<typeof useEngine>;
