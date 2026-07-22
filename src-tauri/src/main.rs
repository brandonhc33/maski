#[cfg(target_os = "linux")]
fn configure_linux_webview() {
    use std::{env, path::Path};

    let uses_wayland = env::var_os("WAYLAND_DISPLAY").is_some();
    let uses_nvidia = Path::new("/proc/driver/nvidia/version").is_file();
    let renderer_override_is_unset = env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none();

    if uses_wayland && uses_nvidia && renderer_override_is_unset {
        // SAFETY: main todavía es monohilo y Tauri/GTK no se ha inicializado.
        // WebKitGTK hereda esta variable al crear sus procesos de renderizado.
        unsafe {
            env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    configure_linux_webview();

    maski_lib::run();
}
