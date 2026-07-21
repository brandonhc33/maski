export type VideoDevice = {
  id: string;
  path: string;
  name: string;
  isVirtual: boolean;
};

export type BackgroundAsset = {
  id: string;
  name: string;
  dataUrl: string;
};

export type SystemStatus = {
  platform: string;
  v4l2loopbackLoaded: boolean;
  virtualCameraDevice: string | null;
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
};

export type ProcessingOptions = {
  mode: "transparent" | "blur" | "color" | "image";
  color: string;
  blurStrength: number;
  detectionSensitivity: number;
  edgeSoftness: number;
  brightness: number;
  contrast: number;
  backgroundId: string | null;
  mirrorCamera: boolean;
  mirrorBackground: boolean;
};

export type CameraProfile = ProcessingOptions & {
  id: string;
  name: string;
  cameraPath: string;
  width: number;
  height: number;
  fps: number;
  modelId: string;
};

export type PreferencesStore = {
  version: number;
  profiles: CameraProfile[];
  activeProfileIds: Record<string, string>;
  lastProfileId: string | null;
};

export type EngineState = "idle" | "starting" | "running" | "stopping" | "error";

export type EngineStatus = {
  state: EngineState;
  selectedCamera: string | null;
  virtualCamera: string | null;
  fps: number;
  backend: string;
  message: string;
};
