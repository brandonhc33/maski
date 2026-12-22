//! Abrir Maski al iniciar sesión: `$XDG_CONFIG_HOME/autostart/maski.desktop`
//! (por defecto `~/.config/autostart`) abre el ejecutable en uso con
//! `--bandeja`. El archivo es el estado: activarlo lo escribe y desactivarlo
//! lo borra, sin una preferencia aparte.
//!
//! Las funciones reciben la carpeta y el ejecutable; sólo `environment` lee
//! el entorno.
use serde::Serialize;
use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
};

/// Abre Maski con la ventana oculta: el icono queda en la bandeja y la cámara
/// virtual en reposo.
pub(crate) const TRAY_ARG: &str = "--bandeja";
const FILE_NAME: &str = "maski.desktop";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutostartStatus {
    pub enabled: bool,
    /// El archivo de autoarranque, exista o no.
    pub path: String,
    /// Activado con otro ejecutable (por ejemplo, el de `tauri dev`): volver a
    /// activarlo pone el que está en uso.
    pub other_executable: Option<String>,
}

/// La carpeta de autoarranque y el ejecutable en uso, según el entorno.
pub(crate) fn environment() -> Result<(PathBuf, PathBuf), String> {
    Ok((
        directory(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )?,
        executable(
            std::env::var_os("APPIMAGE").as_deref(),
            std::env::current_exe(),
        )?,
    ))
}

/// `$XDG_CONFIG_HOME/autostart`; sin ella, o si no es absoluta (la
/// especificación manda ignorarla), `$HOME/.config/autostart`.
pub(crate) fn directory(
    config_home: Option<&OsStr>,
    home: Option<&OsStr>,
) -> Result<PathBuf, String> {
    let absolute =
        |value: Option<&OsStr>| value.map(PathBuf::from).filter(|path| path.is_absolute());
    absolute(config_home)
        .or_else(|| absolute(home).map(|home| home.join(".config")))
        .map(|config| config.join("autostart"))
        .ok_or_else(|| "No se encontró la carpeta de configuración: falta HOME".into())
}

/// El ejecutable que debe abrirse. Dentro de un AppImage es el propio
/// `.AppImage` (`$APPIMAGE`), no su copia montada, que cambia en cada inicio.
pub(crate) fn executable(
    appimage: Option<&OsStr>,
    current: io::Result<PathBuf>,
) -> Result<PathBuf, String> {
    match appimage
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        Some(appimage) => Ok(appimage),
        None => {
            current.map_err(|error| format!("No se pudo saber qué ejecutable está en uso: {error}"))
        }
    }
}

/// Si el archivo de `directory` abre Maski al iniciar sesión y con qué
/// ejecutable.
pub(crate) fn status(directory: &Path, executable: &Path) -> Result<AutostartStatus, String> {
    let path = directory.join(FILE_NAME);
    let (enabled, program) = match fs::read_to_string(&path) {
        Ok(text) => read_entry(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (false, None),
        Err(error) => return Err(format!("No se pudo leer {}: {error}", path.display())),
    };
    let other_executable =
        program.filter(|program| enabled && !same_executable(Path::new(program), executable));
    Ok(AutostartStatus {
        enabled,
        path: path.display().to_string(),
        other_executable,
    })
}

/// Activar escribe el archivo con `executable`, también si ya existía;
/// desactivar lo borra. Repetir cualquiera de los dos no cambia nada.
pub(crate) fn set(
    directory: &Path,
    executable: &Path,
    enabled: bool,
) -> Result<AutostartStatus, String> {
    let path = directory.join(FILE_NAME);
    if enabled {
        let entry = entry(executable)?;
        fs::create_dir_all(directory)
            .map_err(|error| format!("No se pudo crear {}: {error}", directory.display()))?;
        // Por un temporal en la misma carpeta: al iniciar sesión nunca se lee
        // un archivo a medias.
        let temporary = directory.join(format!(".{FILE_NAME}.{}.tmp", std::process::id()));
        fs::write(&temporary, entry)
            .and_then(|()| fs::rename(&temporary, &path))
            .map_err(|error| {
                let _ = fs::remove_file(&temporary);
                format!("No se pudo escribir {}: {error}", path.display())
            })?;
    } else {
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("No se pudo borrar {}: {error}", path.display())),
        }
    }
    status(directory, executable)
}

/// El `.desktop` de autoarranque.
fn entry(executable: &Path) -> Result<String, String> {
    let program = executable
        .to_str()
        .filter(|program| !program.contains(['\n', '\r']))
        .ok_or_else(|| {
            format!(
                "La ruta {} no se puede escribir en un archivo .desktop",
                executable.display()
            )
        })?;
    Ok(format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=Maski\n\
         Comment=Abre Maski en la bandeja con la cámara virtual disponible\n\
         Exec={} {TRAY_ARG}\n\
         Icon=maski\n\
         Terminal=false\n",
        quote_exec(program)
    ))
}

/// Un argumento de `Exec` entre comillas: `"`, `` ` ``, `$` y `\` llevan una
/// barra invertida y `%` se dobla (los códigos de campo). Después, la regla de
/// escape de todo valor de texto duplica cada barra invertida.
fn quote_exec(argument: &str) -> String {
    let mut quoted = String::from("\"");
    for character in argument.chars() {
        if matches!(character, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        } else if character == '%' {
            quoted.push('%');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\")
}

/// Si el grupo `[Desktop Entry]` está activo y el programa de su `Exec`.
fn read_entry(text: &str) -> (bool, Option<String>) {
    let (mut in_entry, mut disabled, mut program) = (false, false, None);
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        let Some((key, value)) = line.split_once('=').filter(|_| in_entry) else {
            continue;
        };
        match (key.trim(), value.trim()) {
            ("Exec", value) => program = exec_program(value),
            // Así lo desactivan KDE y GNOME sin borrarlo.
            ("Hidden", "true") | ("X-GNOME-Autostart-enabled", "false") => disabled = true,
            _ => {}
        }
    }
    (!disabled, program)
}

/// El programa de un valor `Exec`, deshaciendo `quote_exec`; también sin
/// comillas, como lo escribiría otra herramienta.
fn exec_program(value: &str) -> Option<String> {
    let value = unescape_string(value);
    let mut characters = value.trim_start().chars().peekable();
    let mut program = String::new();
    if characters.next_if_eq(&'"').is_some() {
        loop {
            match characters.next()? {
                '"' => break,
                '\\' => program.push(characters.next()?),
                character => program.push(character),
            }
        }
    } else {
        program.extend(characters.take_while(|character| !character.is_whitespace()));
    }
    Some(program.replace("%%", "%")).filter(|program| !program.is_empty())
}

/// La regla de escape de los valores de texto: `\s`, `\n`, `\t`, `\r` y `\\`.
fn unescape_string(value: &str) -> String {
    let mut unescaped = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            unescaped.push(character);
            continue;
        }
        match characters.next() {
            Some('s') => unescaped.push(' '),
            Some('n') => unescaped.push('\n'),
            Some('t') => unescaped.push('\t'),
            Some('r') => unescaped.push('\r'),
            Some('\\') => unescaped.push('\\'),
            Some(other) => {
                unescaped.push('\\');
                unescaped.push(other);
            }
            None => unescaped.push('\\'),
        }
    }
    unescaped
}

/// También a través de enlaces, como `~/.local/bin/maski`.
fn same_executable(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Una carpeta temporal propia de cada prueba, borrada al terminar.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("maski-autoarranque-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn exec_line(text: &str) -> &str {
        text.lines()
            .find_map(|line| line.strip_prefix("Exec="))
            .unwrap()
    }

    #[test]
    fn writes_a_desktop_entry_that_opens_maski_in_the_tray() {
        let temp = TempDir::new("contenido");
        let autostart = temp.0.join("config/autostart");
        let executable = Path::new("/home/ana/.local/share/maski/maski");
        let status = set(&autostart, executable, true).unwrap();
        let path = autostart.join("maski.desktop");
        assert_eq!(
            status,
            AutostartStatus {
                enabled: true,
                path: path.display().to_string(),
                other_executable: None,
            }
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("[Desktop Entry]\nType=Application\nName=Maski\n"));
        assert_eq!(
            exec_line(&text),
            "\"/home/ana/.local/share/maski/maski\" --bandeja"
        );
        assert!(text.contains("\nTerminal=false\n"));
        // Sin temporales en la carpeta.
        assert_eq!(fs::read_dir(&autostart).unwrap().count(), 1);
    }

    #[test]
    fn quotes_spaces_and_reserved_characters_in_exec() {
        let temp = TempDir::new("exec");
        for program in [
            "/home/ana/Mis Aplicaciones/Maski 0.1/maski",
            "/opt/50% \"rara\"/$HOME/`eco`/barra\\maski",
            "/home/ana/año/maski",
        ] {
            set(&temp.0, Path::new(program), true).unwrap();
            let text = fs::read_to_string(temp.0.join("maski.desktop")).unwrap();
            let (enabled, read) = read_entry(&text);
            assert!(enabled);
            assert_eq!(read.as_deref(), Some(program), "{}", exec_line(&text));
            assert!(exec_line(&text).ends_with("\" --bandeja"));
            assert_eq!(
                status(&temp.0, Path::new(program))
                    .unwrap()
                    .other_executable,
                None
            );
        }
        // Las reglas de la especificación: `%` doble y cuatro barras por cada una.
        assert_eq!(
            quote_exec("/a b/50%/c\\d\"e"),
            "\"/a b/50%%/c\\\\\\\\d\\\\\"e\""
        );
        assert!(set(&temp.0, Path::new("/tmp/dos\nlíneas"), true).is_err());
    }

    #[test]
    fn uses_the_appimage_instead_of_its_mounted_copy() {
        let mounted = || Ok(PathBuf::from("/tmp/.mount_MaskiAb12/usr/bin/maski-app"));
        assert_eq!(
            executable(
                Some(OsStr::new("/home/ana/Descargas/Maski.AppImage")),
                mounted()
            )
            .unwrap(),
            Path::new("/home/ana/Descargas/Maski.AppImage")
        );
        // Sin AppImage, vacía o relativa: el ejecutable en uso.
        for appimage in [
            None,
            Some(OsStr::new("")),
            Some(OsStr::new("Maski.AppImage")),
        ] {
            assert_eq!(
                executable(appimage, mounted()).unwrap(),
                Path::new("/tmp/.mount_MaskiAb12/usr/bin/maski-app")
            );
        }
        assert!(executable(None, Err(io::Error::other("sin /proc"))).is_err());
    }

    #[test]
    fn follows_xdg_config_home_or_defaults_to_dot_config() {
        assert_eq!(
            directory(
                Some(OsStr::new("/home/ana/.cfg")),
                Some(OsStr::new("/home/ana"))
            )
            .unwrap(),
            Path::new("/home/ana/.cfg/autostart")
        );
        // Vacía o relativa, la especificación manda ignorarla.
        for config_home in [None, Some(OsStr::new("")), Some(OsStr::new("cfg"))] {
            assert_eq!(
                directory(config_home, Some(OsStr::new("/home/ana"))).unwrap(),
                Path::new("/home/ana/.config/autostart")
            );
        }
        assert!(directory(None, None).is_err());
        assert!(directory(Some(OsStr::new("cfg")), Some(OsStr::new("ana"))).is_err());
    }

    #[test]
    fn enabling_and_disabling_twice_is_harmless() {
        let temp = TempDir::new("dos-veces");
        let autostart = temp.0.join("autostart");
        let executable = Path::new("/usr/bin/maski-app");
        assert!(!status(&autostart, executable).unwrap().enabled);
        // Desactivar sin archivo ni carpeta no falla.
        assert!(!set(&autostart, executable, false).unwrap().enabled);
        let first = set(&autostart, executable, true).unwrap();
        let text = fs::read_to_string(autostart.join("maski.desktop")).unwrap();
        assert_eq!(set(&autostart, executable, true).unwrap(), first);
        assert_eq!(
            fs::read_to_string(autostart.join("maski.desktop")).unwrap(),
            text
        );
        assert!(!set(&autostart, executable, false).unwrap().enabled);
        assert!(!set(&autostart, executable, false).unwrap().enabled);
        assert!(!autostart.join("maski.desktop").exists());
        // La carpeta queda: puede tener los de otras aplicaciones.
        assert!(autostart.is_dir());
    }

    #[test]
    fn notices_another_executable_and_reenabling_replaces_it() {
        let temp = TempDir::new("otro");
        let development = Path::new("/home/ana/proyectos/maski/target/debug/maski-app");
        let installed = Path::new("/home/ana/.local/share/maski/maski");
        set(&temp.0, development, true).unwrap();
        let status_now = status(&temp.0, installed).unwrap();
        assert!(status_now.enabled);
        assert_eq!(status_now.other_executable.as_deref(), development.to_str());
        assert_eq!(
            set(&temp.0, installed, true).unwrap().other_executable,
            None
        );
        let text = fs::read_to_string(temp.0.join("maski.desktop")).unwrap();
        assert_eq!(
            exec_line(&text),
            "\"/home/ana/.local/share/maski/maski\" --bandeja"
        );
    }

    #[test]
    fn reads_entries_written_by_other_tools() {
        // Un enlace al ejecutable cuenta como el mismo.
        let temp = TempDir::new("enlace");
        let real = temp.0.join("maski");
        fs::write(&real, b"").unwrap();
        let link = temp.0.join("enlace-maski");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        fs::write(
            temp.0.join("maski.desktop"),
            format!(
                "[Desktop Entry]\nName=Maski\nExec = {} %U\n[Desktop Action Nueva]\nExec=otro\n",
                link.display()
            ),
        )
        .unwrap();
        let read = status(&temp.0, &real).unwrap();
        assert!(read.enabled);
        assert_eq!(read.other_executable, None);
        // Desactivado por el escritorio sin borrarlo.
        for disabled in ["Hidden=true", "X-GNOME-Autostart-enabled=false"] {
            let (enabled, _) = read_entry(&format!("[Desktop Entry]\nExec=maski\n{disabled}\n"));
            assert!(!enabled, "{disabled}");
        }
        assert_eq!(
            exec_program("/usr/bin/maski\\s--bandeja"),
            Some("/usr/bin/maski".into())
        );
    }
}
