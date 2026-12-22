use crate::{
    pipeline::NativeEffectSettings,
    preview::Preview,
    service::ServiceHandle,
    types::{EngineStatus, SourceKind},
    veadotube_client::VeadotubeClient,
};
use std::sync::{
    Arc, Mutex, RwLock,
    atomic::{AtomicBool, AtomicU64},
};
use tauri::menu::{CheckMenuItem, IconMenuItem, Submenu};

pub struct TrayUi {
    pub start: IconMenuItem<tauri::Wry>,
    pub standby: IconMenuItem<tauri::Wry>,
    pub stop: IconMenuItem<tauri::Wry>,
    /// Submenú «Perfil»: un elemento por perfil de `profiles` con su id, o
    /// uno desactivado si no hay perfiles; el marcado es `profiles.active`.
    pub profile: Submenu<tauri::Wry>,
    pub profile_items: Vec<(String, CheckMenuItem<tauri::Wry>)>,
    pub profiles: crate::preferences::TrayProfiles,
    /// Submenú «Origen»: la marcada es `EngineStatus::source`.
    pub source_camera: CheckMenuItem<tauri::Wry>,
    pub source_veadotube: CheckMenuItem<tauri::Wry>,
    pub quit: IconMenuItem<tauri::Wry>,
}

pub struct AppState {
    /// Serializa inicio, detención y cambio de modelo, incluida la bandeja.
    /// Nunca lo necesitan las consultas ni los hilos del servicio de salida.
    pub engine_operation: Mutex<()>,
    pub model_download: Mutex<()>,
    pub background_library_operation: Mutex<()>,
    pub backgrounds: Mutex<crate::background_cache::BackgroundCache>,
    pub options_revision: AtomicU64,
    pub device_monitor: Mutex<Option<crate::device_watch::DeviceMonitor>>,
    pub engine: Arc<Mutex<EngineStatus>>,
    pub service: Mutex<Option<ServiceHandle>>,
    /// La cámara virtual con el motor detenido; nunca a la vez que `service`.
    pub idle_output: Mutex<Option<crate::idle_output::IdleOutput>>,
    /// Fuente elegida; el selector y la bandeja la guardan también en el
    /// perfil activo y aplicar un perfil la cambia.
    pub source: Mutex<SourceKind>,
    /// Cliente de la API de veadotube: existe mientras la fuente elegida es
    /// veadotube, con o sin el motor en marcha.
    pub veadotube: Mutex<Option<VeadotubeClient>>,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub preview: Arc<Preview>,
    /// App que usa la cámara, ya atendida por `follow_application`.
    pub followed_app: Mutex<Option<String>>,
    /// En modo mini, el tamaño al que volver y si estaba maximizada.
    pub window_before_mini: Mutex<Option<(tauri::LogicalSize<f64>, bool)>>,
    pub standby: Arc<AtomicBool>,
    pub tray_ui: Mutex<Option<TrayUi>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            engine_operation: Mutex::new(()),
            model_download: Mutex::new(()),
            background_library_operation: Mutex::new(()),
            backgrounds: Mutex::new(crate::background_cache::BackgroundCache::default()),
            options_revision: AtomicU64::new(0),
            device_monitor: Mutex::new(None),
            engine: Arc::new(Mutex::new(EngineStatus::default())),
            service: Mutex::new(None),
            idle_output: Mutex::new(None),
            source: Mutex::new(SourceKind::Camera),
            veadotube: Mutex::new(None),
            settings: Arc::new(RwLock::new(NativeEffectSettings::default())),
            preview: Arc::new(Preview::new(true)),
            followed_app: Mutex::new(None),
            window_before_mini: Mutex::new(None),
            standby: Arc::new(AtomicBool::new(false)),
            tray_ui: Mutex::new(None),
        }
    }
}
