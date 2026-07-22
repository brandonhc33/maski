use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundAsset {
    pub id: String,
    pub name: String,
    pub data_url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemStatus {
    pub platform: String,
    pub v4l2loopback_loaded: bool,
    pub virtual_camera_device: Option<String>,
    pub cuda_available: bool,
    pub model_available: bool,
    pub model_path: String,
    pub active_model_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineStatus {
    pub state: EngineState,
    pub selected_camera: Option<String>,
    pub virtual_camera: Option<String>,
    pub camera_connected: bool,
    pub consumer_connected: bool,
    pub fps: u32,
    pub inference_latency_p50_ms: Option<f64>,
    pub inference_latency_p95_ms: Option<f64>,
    pub backend: String,
    pub message: String,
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
            selected_camera: None,
            virtual_camera: maski_linux::maski_virtual_camera(),
            camera_connected: false,
            consumer_connected: false,
            fps: 0,
            inference_latency_p50_ms: None,
            inference_latency_p95_ms: None,
            backend: "NoopSegmenter".to_string(),
            message: "Motor detenido".to_string(),
        }
    }
}
