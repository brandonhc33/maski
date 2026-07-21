use crate::{
    pipeline::{NativeEffectSettings, PipelineHandle},
    types::EngineStatus,
};
use std::sync::{Arc, Mutex, RwLock, atomic::AtomicBool};
use tauri::menu::MenuItem;

pub struct TrayUi {
    pub status: MenuItem<tauri::Wry>,
    pub toggle: MenuItem<tauri::Wry>,
    pub quit: MenuItem<tauri::Wry>,
}

pub struct AppState {
    pub engine: Arc<Mutex<EngineStatus>>,
    pub pipeline: Mutex<Option<PipelineHandle>>,
    pub settings: Arc<RwLock<NativeEffectSettings>>,
    pub preview_enabled: Arc<AtomicBool>,
    pub tray_ui: Mutex<Option<TrayUi>>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            engine: Arc::new(Mutex::new(EngineStatus::default())),
            pipeline: Mutex::new(None),
            settings: Arc::new(RwLock::new(NativeEffectSettings::default())),
            preview_enabled: Arc::new(AtomicBool::new(true)),
            tray_ui: Mutex::new(None),
        }
    }
}
