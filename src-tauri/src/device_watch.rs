use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};

pub(crate) struct DeviceMonitor {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl DeviceMonitor {
    pub(crate) fn start(app: AppHandle) -> Result<Self, String> {
        let watcher = maski_linux::VideoDeviceWatcher::new()
            .map_err(|error| format!("No se pudo vigilar /dev: {error}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("maski-device-watch".into())
            .spawn(move || {
                let mut changed_at = None;
                while !worker_stop.load(Ordering::Acquire) {
                    match watcher.has_changes() {
                        Ok(true) => changed_at = Some(Instant::now()),
                        Ok(false) => {}
                        Err(error) => {
                            crate::diagnostics::record_error(&format!(
                                "Vigilancia de cámaras: {error}"
                            ));
                            let _ = app.emit(
                                "video-device-watch-error",
                                "No se pudo vigilar las cámaras. Usa Actualizar cámaras.",
                            );
                            break;
                        }
                    }
                    // udev puede tardar en establecer permisos; agrupar las ráfagas.
                    if changed_at.is_some_and(|time| time.elapsed() >= Duration::from_millis(300)) {
                        changed_at = None;
                        let _ =
                            app.emit("video-devices-changed", maski_linux::list_video_devices());
                        // Por ejemplo, al cargar v4l2loopback con Maski abierto.
                        crate::idle_output::retry(&app);
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            })
            .map_err(|error| format!("No se pudo iniciar la vigilancia de cámaras: {error}"))?;
        Ok(Self {
            stop,
            join: Some(join),
        })
    }
}

impl Drop for DeviceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}
