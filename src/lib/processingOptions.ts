import type { CameraBrightnessMode, ProcessingOptions, SegmentationQuality } from "./types";

const segmentationQualities: SegmentationQuality[] = ["auto", "performance", "detail"];
const cameraBrightnessModes: CameraBrightnessMode[] = ["camera", "manual", "auto"];

function percentage(value: number, min = 0, max = 100) {
  return Math.min(max, Math.max(min, Math.round(value / 5) * 5));
}

/** Mantiene los mismos valores al cargar perfiles, aplicar efectos y arrancar. */
export function createProcessingOptions(source: Partial<ProcessingOptions> = {}): ProcessingOptions {
  return {
    mode: source.mode ?? "blur",
    color: source.color ?? "#7654d6",
    blurStrength: percentage(source.blurStrength ?? 50),
    detectionSensitivity: percentage(source.detectionSensitivity ?? 65),
    edgeSoftness: percentage(source.edgeSoftness ?? 40),
    temporalSmoothing: percentage(source.temporalSmoothing ?? 65),
    brightness: percentage(source.brightness ?? 100, 50, 150),
    contrast: percentage(source.contrast ?? 100, 50, 150),
    backgroundId: source.backgroundId ?? null,
    standbyBackgroundId: source.standbyBackgroundId ?? null,
    videoResolution: source.videoResolution === "720" || source.videoResolution === "1080" || source.videoResolution === "original" ? source.videoResolution : "auto",
    standbyVideoResolution: source.standbyVideoResolution ?? "original",
    mirrorComposition: source.mirrorComposition ?? false,
    mirrorCamera: source.mirrorCamera ?? false,
    mirrorBackground: source.mirrorBackground ?? false,
    mirrorStandbyBackground: source.mirrorStandbyBackground ?? false,
    prioritizeFrameRate: source.prioritizeFrameRate ?? false,
    segmentationQuality: segmentationQualities.includes(source.segmentationQuality as SegmentationQuality)
      ? source.segmentationQuality as SegmentationQuality
      : "auto",
    cameraBrightnessMode: cameraBrightnessModes.includes(source.cameraBrightnessMode as CameraBrightnessMode)
      ? source.cameraBrightnessMode as CameraBrightnessMode
      : "camera",
    cameraBrightness: percentage(source.cameraBrightness ?? 50),
    // Los perfiles anteriores usan la cámara y no tienen expresión.
    source: source.source === "veadotube" ? "veadotube" : "camera",
    expression: source.expression ?? null,
  };
}
