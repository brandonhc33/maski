//! Tipos y contratos independientes de la interfaz y del sistema operativo.

use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum MaskiError {
    #[error("dimensiones inválidas: {width}x{height}")]
    InvalidDimensions { width: usize, height: usize },
    #[error("el buffer contiene {actual} valores y se esperaban {expected}")]
    InvalidBuffer { actual: usize, expected: usize },
    #[error("el motor de segmentación no está disponible: {0}")]
    SegmenterUnavailable(String),
    #[error("error de procesamiento: {0}")]
    Processing(String),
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

/// Calidad del recorte elegida en el perfil. Cada familia la traduce a su
/// entrada; los modelos de tamaño fijo la ignoran. Los perfiles anteriores
/// reciben `Auto` por defecto.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SegmentationQuality {
    #[default]
    Auto,
    /// Menor carga: la entrada más pequeña que ofrezca la familia.
    Performance,
    /// Más detalle en bordes, aunque no alcance la cadencia en CPU.
    Detail,
}

/// Tamaño del tensor RGB planar (NCHW, valores 0..1) que espera el motor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputSize {
    pub width: usize,
    pub height: usize,
}

impl InputSize {
    pub fn pixels(self) -> usize {
        self.width * self.height
    }
}

/// Alfa crudo del modelo (0 = fondo, 1 = persona) con las dimensiones reales
/// de su salida, que pueden diferir de la entrada.
#[derive(Debug, Clone, PartialEq)]
pub struct AlphaMap {
    pub values: Vec<f32>,
    pub width: usize,
    pub height: usize,
}

impl AlphaMap {
    pub fn new(values: Vec<f32>, width: usize, height: usize) -> Result<Self, MaskiError> {
        if width == 0 || height == 0 {
            return Err(MaskiError::InvalidDimensions { width, height });
        }
        if values.len() != width * height {
            return Err(MaskiError::InvalidBuffer {
                actual: values.len(),
                expected: width * height,
            });
        }
        Ok(Self {
            values,
            width,
            height,
        })
    }
}

/// Contrato común de los modelos de segmentación (RVM, MediaPipe…).
///
/// El pipeline reduce cada frame al tamaño que devuelve `configure` y entrega
/// RGB planar normalizado; umbral, bordes y suavizado temporal se aplican
/// después sobre el alfa, igual para todas las familias.
pub trait SegmentationEngine: Send {
    fn name(&self) -> &str;

    /// Elige la entrada para la calidad y el tamaño de captura de este frame.
    /// Devuelve `true` si cambió respecto a la llamada anterior; en ese caso el
    /// motor ya descartó su estado temporal.
    fn configure(
        &mut self,
        quality: SegmentationQuality,
        frame_width: u32,
        frame_height: u32,
    ) -> (InputSize, bool);

    /// Segmenta un frame del tamaño configurado. Un error conserva el estado
    /// temporal anterior.
    fn segment(&mut self, rgb_planar: Vec<f32>) -> Result<AlphaMap, MaskiError>;

    /// Descarta el estado temporal (memoria recurrente) del motor.
    fn reset(&mut self);
}

/// Motor sin modelo para pruebas: toda la imagen es persona.
#[derive(Debug, Default)]
pub struct NoopSegmenter {
    configured: Option<InputSize>,
}

impl SegmentationEngine for NoopSegmenter {
    fn name(&self) -> &str {
        "NoopSegmenter"
    }

    fn configure(&mut self, _quality: SegmentationQuality, _: u32, _: u32) -> (InputSize, bool) {
        let size = InputSize {
            width: 16,
            height: 9,
        };
        let changed = self.configured.replace(size) != Some(size);
        (size, changed)
    }

    fn segment(&mut self, rgb_planar: Vec<f32>) -> Result<AlphaMap, MaskiError> {
        let size = self
            .configured
            .ok_or_else(|| MaskiError::Processing("motor sin configurar".into()))?;
        if rgb_planar.len() != size.pixels() * 3 {
            return Err(MaskiError::InvalidBuffer {
                actual: rgb_planar.len(),
                expected: size.pixels() * 3,
            });
        }
        AlphaMap::new(vec![1.0; size.pixels()], size.width, size.height)
    }

    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_alpha_dimensions() {
        assert!(matches!(
            AlphaMap::new(vec![0.0; 3], 2, 2),
            Err(MaskiError::InvalidBuffer { .. })
        ));
        assert!(matches!(
            AlphaMap::new(Vec::new(), 0, 2),
            Err(MaskiError::InvalidDimensions { .. })
        ));
    }

    #[test]
    fn noop_segmenter_reports_changes_and_returns_opaque_alpha() {
        let mut engine = NoopSegmenter::default();
        assert!(engine.segment(vec![0.0; 3]).is_err());
        let (size, changed) = engine.configure(SegmentationQuality::Auto, 1280, 720);
        assert!(changed);
        assert!(!engine.configure(SegmentationQuality::Detail, 640, 480).1);
        assert!(engine.segment(vec![0.0; 3]).is_err());
        let alpha = engine.segment(vec![0.5; size.pixels() * 3]).unwrap();
        assert_eq!((alpha.width, alpha.height), (size.width, size.height));
        assert!(alpha.values.iter().all(|value| *value == 1.0));
    }

    #[test]
    fn segmentation_quality_keeps_the_profile_format() {
        assert_eq!(
            serde_json::to_string(&SegmentationQuality::Performance).unwrap(),
            "\"performance\""
        );
        let quality: SegmentationQuality = serde_json::from_str("\"detail\"").unwrap();
        assert_eq!(quality, SegmentationQuality::Detail);
    }
}
