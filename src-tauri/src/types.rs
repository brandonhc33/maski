use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundAsset {
    pub id: String,
    pub name: String,
    pub thumbnail_path: String,
    pub video_variants: Vec<BackgroundVideoVariant>,
    pub kind: BackgroundKind,
    pub video_heights: Vec<u32>,
    pub duration_seconds: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundVideoVariant {
    pub resolution: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BackgroundKind {
    Image,
    Video,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemStatus {
    pub platform: String,
    pub v4l2loopback_loaded: bool,
    pub virtual_camera_device: Option<String>,
    /// `None` sin cámara virtual o si QUERYCAP no pudo consultarla.
    pub virtual_camera_exclusive_caps: Option<bool>,
    pub cuda_available: bool,
    pub model_available: bool,
    pub model_path: String,
    pub active_model_id: Option<String>,
}

/// Origen del primer plano: la webcam con RVM o el avatar de veadotube.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Camera,
    Veadotube,
}

/// Expresiones de veadotube para la pestaña Cámara (`veadotube-expressions-changed`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VeadotubeExpressions {
    pub connected: bool,
    /// Qué pasa y qué hacer cuando no hay expresiones que mostrar.
    pub message: String,
    /// Un grupo por nodo `stateEvents`; mini tiene uno.
    pub groups: Vec<ExpressionGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionGroup {
    pub id: String,
    pub name: String,
    pub current: Option<String>,
    pub expressions: Vec<Expression>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Expression {
    pub id: String,
    pub name: String,
    /// PNG validado como URL `data:`.
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub state: EngineState,
    pub source: SourceKind,
    pub standby: bool,
    pub selected_camera: Option<String>,
    pub virtual_camera: Option<String>,
    /// Con el motor detenido, la cámara virtual sigue abierta y publica la
    /// imagen de espera (`idle_output`).
    pub idle_output: bool,
    pub camera_connected: bool,
    pub consumer_connected: bool,
    /// Nombre de la app que usa la cámara, si se reconoce.
    pub consumer_app: Option<String>,
    /// Nadie mira la cámara ni la ventana: se publica a ritmo mínimo.
    pub resting: bool,
    pub fps: u32,
    pub latency: StageLatencies,
    pub backend: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencySummary {
    pub p50_ms: f64,
    pub p95_ms: f64,
}

/// Latencias p50/p95 por etapa del pipeline. `capture` mide el intervalo entre
/// frames entregados por la webcam (según el driver si la captura es directa);
/// el resto, el tiempo de trabajo de cada etapa.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StageLatencies {
    pub capture: Option<LatencySummary>,
    pub decode: Option<LatencySummary>,
    pub preprocess: Option<LatencySummary>,
    pub inference: Option<LatencySummary>,
    pub postprocess: Option<LatencySummary>,
    pub compose: Option<LatencySummary>,
    pub convert: Option<LatencySummary>,
    pub write: Option<LatencySummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub enum EngineState {
    Idle,
    Starting,
    Running,
    Stopping,
    Error,
}

impl Default for EngineStatus {
    fn default() -> Self {
        Self {
            state: EngineState::Idle,
            source: SourceKind::Camera,
            standby: false,
            selected_camera: None,
            virtual_camera: maski_linux::maski_virtual_camera(),
            idle_output: false,
            camera_connected: false,
            consumer_connected: false,
            consumer_app: None,
            resting: false,
            fps: 0,
            latency: StageLatencies::default(),
            backend: "NoopSegmenter".to_string(),
            message: "Motor detenido".to_string(),
        }
    }
}
