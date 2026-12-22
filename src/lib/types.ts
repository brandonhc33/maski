export type VideoDevice = {
  id: string;
  path: string;
  name: string;
  isVirtual: boolean;
};

export type VideoFormat = {
  pixelFormat: string;
  description: string;
  width: number;
  height: number;
  frameRates: number[];
};

/** Cada uso tiene su biblioteca: la del fondo habitual y la del de espera. */
export type BackgroundLibrary = "background" | "standby";

export type BackgroundAsset = {
  id: string;
  name: string;
  dataUrl: string;
  videoVariants: { resolution: string; width: number; height: number }[];
  kind: "image" | "video";
  videoHeights: number[];
  durationSeconds: number | null;
};

export type SystemStatus = {
  platform: string;
  v4l2loopbackLoaded: boolean;
  virtualCameraDevice: string | null;
  virtualCameraExclusiveCaps: boolean | null;
  cudaAvailable: boolean;
  modelAvailable: boolean;
  modelPath: string;
  activeModelId: string | null;
};

export type ModelDescriptor = {
  id: string;
  name: string;
  family: string;
  variant: string;
  precision: string;
  file: string;
  sizeBytes: number;
  sha256: string;
  license: string;
  source: string;
  downloadUrl: string;
  recommendedFor: string;
  available: boolean;
  active: boolean;
  compatible: boolean;
  unavailableReason: string | null;
  /** Ancho y alto fijos de la entrada; la calidad del perfil no los cambia. */
  fixedInput: [number, number] | null;
};

/** Entrada del modelo: automática, 256×144 o 640×360 con refinador. */
export type SegmentationQuality = "auto" | "performance" | "detail";

/** Control `brightness` de la webcam: sin cambios, manual o automático. */
export type CameraBrightnessMode = "camera" | "manual" | "auto";

export type VideoResolution = "auto" | "720" | "1080" | "original";

export type ProcessingOptions = {
  mode: "transparent" | "blur" | "color" | "image";
  color: string;
  blurStrength: number;
  detectionSensitivity: number;
  edgeSoftness: number;
  temporalSmoothing: number;
  brightness: number;
  contrast: number;
  backgroundId: string | null;
  standbyBackgroundId: string | null;
  videoResolution: VideoResolution;
  standbyVideoResolution: VideoResolution;
  mirrorComposition: boolean;
  mirrorCamera: boolean;
  mirrorBackground: boolean;
  mirrorStandbyBackground: boolean;
  prioritizeFrameRate: boolean;
  segmentationQuality: SegmentationQuality;
  cameraBrightnessMode: CameraBrightnessMode;
  /** Porcentaje del rango de la webcam en modo manual. */
  cameraBrightness: number;
  /** Fuente del perfil; el selector muestra la activa (`EngineStatus.source`). */
  source: SourceKind;
  /** La última elegida en Maski; aplicar el perfil la pone si existe en el avatar. */
  expression: PreferredExpression | null;
};

export type CameraProfile = ProcessingOptions & {
  id: string;
  name: string;
  cameraPath: string;
  width: number;
  height: number;
  fps: number;
  modelId: string;
  /** Ids de las apps que activan el perfil: su nombre en minúsculas. */
  apps?: string[];
};

/** Abrir Maski al iniciar sesión: el archivo de autoarranque es el estado. */
export type AutostartStatus = {
  enabled: boolean;
  /** El archivo `.desktop`, exista o no. */
  path: string;
  /** Activado con otro ejecutable; volver a activarlo pone el que está en uso. */
  otherExecutable: string | null;
};

export type PreferencesStore = {
  version: number;
  profiles: CameraProfile[];
  activeProfileIds: Record<string, string>;
  lastProfileId: string | null;
  /** Con el que Maski empieza siempre; sin él, con el último usado. */
  startupProfileId?: string | null;
};

export type EngineState = "idle" | "starting" | "running" | "stopping" | "error";

/** Origen del primer plano: la webcam con el modelo o el avatar de veadotube. */
export type SourceKind = "camera" | "veadotube";

/** Expresión de un perfil: el estado `expression` del nodo `group` (en mini, `mini`). */
export type PreferredExpression = { group: string; expression: string };

/** Estado del avatar en veadotube; la miniatura es un PNG en URL `data:`. */
export type Expression = { id: string; name: string; thumbnail: string | null };

/** Un nodo `stateEvents` de veadotube; mini tiene uno. */
export type ExpressionGroup = { id: string; name: string; current: string | null; expressions: Expression[] };

export type VeadotubeExpressions = {
  connected: boolean;
  /** Qué pasa y qué hacer cuando no hay expresiones que mostrar. */
  message: string;
  groups: ExpressionGroup[];
};

export type LatencySummary = { p50Ms: number; p95Ms: number };

export type StageLatencies = {
  capture: LatencySummary | null;
  decode: LatencySummary | null;
  preprocess: LatencySummary | null;
  inference: LatencySummary | null;
  postprocess: LatencySummary | null;
  compose: LatencySummary | null;
  convert: LatencySummary | null;
  write: LatencySummary | null;
};

export type EngineStatus = {
  state: EngineState;
  source: SourceKind;
  standby: boolean;
  selectedCamera: string | null;
  virtualCamera: string | null;
  /** Detenido, la cámara virtual sigue abierta con la imagen de espera. */
  idleOutput: boolean;
  cameraConnected: boolean;
  consumerConnected: boolean;
  /** Nombre de la app que usa la cámara, si se reconoce. */
  consumerApp?: string | null;
  /** Nadie mira la cámara ni la ventana: el motor trabaja al mínimo. */
  resting?: boolean;
  fps: number;
  latency: StageLatencies;
  backend: string;
  message: string;
};

export type ModelDownloadProgress = {
  modelId: string;
  downloadedBytes: number;
  totalBytes: number;
  stage: "downloading" | "verifying" | "complete" | "error";
};
