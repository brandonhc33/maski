//! Tipos y contratos independientes de la interfaz y del sistema operativo.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MaskiError {
    #[error("dimensiones de frame inválidas: {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("el buffer contiene {actual} bytes y se esperaban {expected}")]
    InvalidBuffer { actual: usize, expected: usize },
    #[error("el motor de segmentación no está disponible: {0}")]
    SegmenterUnavailable(String),
    #[error("error de procesamiento: {0}")]
    Processing(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Pixeles RGBA8, cuatro bytes por pixel.
    pub rgba: Vec<u8>,
}

impl Frame {
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> Result<Self, MaskiError> {
        if width == 0 || height == 0 {
            return Err(MaskiError::InvalidDimensions { width, height });
        }

        let expected = width as usize * height as usize * 4;
        if rgba.len() != expected {
            return Err(MaskiError::InvalidBuffer {
                actual: rgba.len(),
                expected,
            });
        }

        Ok(Self {
            width,
            height,
            rgba,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mask {
    pub width: u32,
    pub height: u32,
    /// Canal alfa normalizado en bytes: 0 = fondo, 255 = sujeto.
    pub alpha: Vec<u8>,
}

impl Mask {
    pub fn opaque(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            alpha: vec![255; width as usize * height as usize],
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessingOptions {
    pub threshold: f32,
    pub feather: f32,
    pub temporal_smoothing: f32,
}

impl Default for ProcessingOptions {
    fn default() -> Self {
        Self {
            threshold: 0.5,
            feather: 0.15,
            temporal_smoothing: 0.7,
        }
    }
}

/// Contrato común para MODNet, RVM, MediaPipe u otros modelos ONNX.
pub trait SegmentationEngine: Send {
    fn name(&self) -> &'static str;
    fn process(&mut self, frame: &Frame, options: ProcessingOptions) -> Result<Mask, MaskiError>;
}

/// Implementación segura para desarrollar la UI antes de integrar ONNX Runtime.
#[derive(Debug, Default)]
pub struct NoopSegmenter;

impl SegmentationEngine for NoopSegmenter {
    fn name(&self) -> &'static str {
        "NoopSegmenter"
    }

    fn process(&mut self, frame: &Frame, _options: ProcessingOptions) -> Result<Mask, MaskiError> {
        Ok(Mask::opaque(frame.width, frame.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_rgba_buffer_length() {
        let error = Frame::new(2, 2, vec![0; 4]).unwrap_err();
        assert!(matches!(error, MaskiError::InvalidBuffer { .. }));
    }

    #[test]
    fn noop_segmenter_returns_opaque_mask() {
        let frame = Frame::new(2, 2, vec![0; 16]).unwrap();
        let mut engine = NoopSegmenter;
        let mask = engine
            .process(&frame, ProcessingOptions::default())
            .unwrap();
        assert_eq!(mask.alpha, vec![255; 4]);
    }
}
