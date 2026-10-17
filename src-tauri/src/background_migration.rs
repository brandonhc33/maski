//! Reparte la biblioteca única anterior (`backgrounds/`) entre la del fondo
//! habitual y la del fondo de espera. Sólo mueve o enlaza: nunca copia ni
//! borra un fondo, y repetirla tras una interrupción completa lo que falta.

use crate::{
    background_library::{BackgroundLibrary, is_background},
    preferences::CameraProfile,
};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

/// Registro de la migración dentro de `backgrounds/`.
pub(crate) const LOG_NAME: &str = "migracion.log";

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct MigrationSummary {
    /// Fondos que salieron de la raíz.
    pub moved: usize,
    /// Enlaces duros creados para los fondos que usan las dos bibliotecas.
    pub linked: usize,
    /// Fondos que siguen en la raíz; se reintentan en el siguiente arranque.
    pub failed: usize,
}

/// Bibliotecas de un fondo según los perfiles: un id de `backgroundId` va a la
/// habitual aunque el perfil no esté en modo Imagen, y los que no usa ningún
/// perfil también van a la habitual.
fn destinations(id: &str, profiles: &[CameraProfile]) -> Vec<BackgroundLibrary> {
    let background = profiles
        .iter()
        .any(|profile| profile.background_id.as_deref() == Some(id));
    let standby = profiles
        .iter()
        .any(|profile| profile.standby_background_id.as_deref() == Some(id));
    match (background, standby) {
        (true, true) => vec![BackgroundLibrary::Background, BackgroundLibrary::Standby],
        (false, true) => vec![BackgroundLibrary::Standby],
        _ => vec![BackgroundLibrary::Background],
    }
}

/// Migra la biblioteca de Maski al abrir, antes de atender comandos.
pub(crate) fn migrate_app_library(app: &AppHandle) {
    let root = match crate::background_library::root(app) {
        Ok(root) => root,
        Err(error) => {
            crate::diagnostics::record_error(&error);
            return;
        }
    };
    let state = app.state::<crate::state::AppState>();
    let _operation = state.background_library_operation.lock();
    let store = crate::preferences::load(app);
    migrate(
        &root,
        store
            .as_ref()
            .map(|store| store.profiles.as_slice())
            .map_err(Clone::clone),
    );
}

/// Migra los fondos que queden en la raíz. Sin ninguno no escribe nada.
pub(crate) fn migrate(root: &Path, profiles: Result<&[CameraProfile], String>) -> MigrationSummary {
    let mut summary = MigrationSummary::default();
    let mut legacy: Vec<_> = match fs::read_dir(root) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| is_background(path))
            .collect(),
        Err(error) => {
            crate::diagnostics::record_error(&format!(
                "No se pudo revisar la biblioteca de fondos anterior: {error}"
            ));
            return summary;
        }
    };
    if legacy.is_empty() {
        return summary;
    }
    legacy.sort();
    let mut log = Log::open(root);
    let profiles = match profiles {
        Ok(profiles) => profiles,
        Err(error) => {
            // Sin saber qué usa cada perfil no se reparte nada.
            log.error(&format!(
                "No se migran {} fondos: no se pudieron leer los perfiles ({error})",
                legacy.len()
            ));
            summary.failed = legacy.len();
            return summary;
        }
    };
    log.line(&format!(
        "Inicio: {} fondos en la raíz y {} perfiles",
        legacy.len(),
        profiles.len()
    ));
    for path in legacy {
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            log.error(&format!(
                "{} no tiene un nombre UTF-8; se queda en la raíz",
                path.display()
            ));
            summary.failed += 1;
            continue;
        };
        match migrate_background(root, id, &destinations(id, profiles), &mut log) {
            Ok(linked) => {
                summary.moved += 1;
                summary.linked += linked;
            }
            Err(error) => {
                log.error(&format!("{id}: {error}; se queda en la raíz"));
                summary.failed += 1;
            }
        }
    }
    // `remove_dir` sólo retira la carpeta vacía: las miniaturas que queden
    // (de fondos que siguen en la raíz o sin fondo) no se tocan.
    match fs::remove_dir(root.join("thumbnails")) {
        Ok(()) => log.line("Carpeta thumbnails anterior vacía retirada"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => log.line("Quedan miniaturas en thumbnails/; no se borran"),
    }
    log.line(&format!(
        "Fin: {} fondos movidos, {} enlazados y {} en la raíz por errores",
        summary.moved, summary.linked, summary.failed
    ));
    summary
}

/// Enlaza el fondo en todas sus bibliotecas menos la última y lo mueve a ésta.
/// Devuelve los enlaces nuevos. El `rename` desde la raíz es el último paso:
/// si algo falla antes, el fondo sigue en la raíz y la siguiente pasada omite
/// los destinos ya completos.
fn migrate_background(
    root: &Path,
    id: &str,
    destinations: &[BackgroundLibrary],
    log: &mut Log,
) -> io::Result<usize> {
    let source = root.join(id);
    let thumbnail = root.join("thumbnails").join(format!("{id}.png"));
    let (last, linked_libraries) = destinations
        .split_last()
        .expect("cada fondo tiene al menos una biblioteca");
    let target_directory = root.join(last.folder());
    let target = target_directory.join(id);
    // Nunca se reemplaza un fondo que ya esté en la biblioteca.
    if exists(&target) {
        return Err(io::Error::other(format!("ya existe en {}", last.folder())));
    }
    let mut linked = 0;
    for library in linked_libraries {
        let directory = root.join(library.folder());
        fs::create_dir_all(directory.join("thumbnails"))?;
        let destination = directory.join(id);
        if !exists(&destination) {
            link_background(&source, &destination)?;
            log.line(&format!("Enlazado {id} → {}", library.folder()));
            linked += 1;
        }
        let linked_thumbnail = directory.join("thumbnails").join(format!("{id}.png"));
        if thumbnail.is_file() && !exists(&linked_thumbnail) {
            fs::hard_link(&thumbnail, linked_thumbnail)?;
        }
    }
    fs::create_dir_all(target_directory.join("thumbnails"))?;
    // La miniatura va antes que el fondo: si se interrumpe entre ambos, el
    // fondo sigue en la raíz y no queda una miniatura huérfana en ella.
    let target_thumbnail = target_directory
        .join("thumbnails")
        .join(format!("{id}.png"));
    if thumbnail.is_file() && !exists(&target_thumbnail) {
        fs::rename(&thumbnail, target_thumbnail)?;
    }
    fs::rename(&source, &target)?;
    log.line(&format!("Movido {id} → {}", last.folder()));
    Ok(linked)
}

/// Enlaza un archivo o una carpeta `.video` de archivos sin copiar datos. La
/// carpeta se completa aparte (`<id>.migrando`, que la biblioteca no lista) y
/// se publica con un `rename`; una interrupción la retoma sin borrar nada.
fn link_background(source: &Path, destination: &Path) -> io::Result<()> {
    if !source.is_dir() {
        return fs::hard_link(source, destination);
    }
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::other("destino sin nombre"))?;
    let temporary = destination.with_file_name(format!("{name}.migrando"));
    match fs::create_dir(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err(io::Error::other(format!(
                "{} no es un archivo",
                entry.path().display()
            )));
        }
        let linked = temporary.join(entry.file_name());
        if !exists(&linked) {
            fs::hard_link(entry.path(), linked)?;
        }
    }
    fs::rename(temporary, destination)
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Registro añadido al final de `migracion.log`; si no se puede abrir, los
/// errores siguen llegando al diagnóstico.
struct Log(Option<fs::File>);

impl Log {
    fn open(root: &Path) -> Self {
        match fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join(LOG_NAME))
        {
            Ok(file) => Self(Some(file)),
            Err(error) => {
                crate::diagnostics::record_error(&format!(
                    "No se pudo abrir el registro de la migración de fondos: {error}"
                ));
                Self(None)
            }
        }
    }

    fn line(&mut self, text: &str) {
        if let Some(file) = &mut self.0 {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_secs());
            let _ = writeln!(file, "{} {text}", utc_timestamp(seconds));
        }
    }

    fn error(&mut self, text: &str) {
        self.line(&format!("Error: {text}"));
        crate::diagnostics::record_error(&format!("Migración de fondos: {text}"));
    }
}

/// Fecha UTC del registro (algoritmo `civil_from_days` de Howard Hinnant).
fn utc_timestamp(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let time = seconds % 86_400;
    let era_days = days + 719_468;
    let era = era_days.div_euclid(146_097);
    let day_of_era = era_days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        time / 3_600,
        time % 3_600 / 60,
        time % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::BTreeMap,
        os::unix::fs::MetadataExt,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "maski-migration-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn profile(background: Option<&str>, standby: Option<&str>) -> CameraProfile {
        serde_json::from_value(serde_json::json!({
            "name": "Prueba",
            "cameraPath": "/dev/video0",
            "width": 1280,
            "height": 720,
            "fps": 30,
            "modelId": "rvm",
            "mode": "blur",
            "color": "#000000",
            "blurStrength": 40,
            "detectionSensitivity": 60,
            "edgeSoftness": 40,
            "backgroundId": background,
            "standbyBackgroundId": standby,
        }))
        .unwrap()
    }

    /// Fondo antiguo en la raíz con su miniatura; los videos llevan dos archivos.
    fn legacy(root: &Path, id: &str) {
        fs::create_dir_all(root.join("thumbnails")).unwrap();
        if id.ends_with(".video") {
            fs::create_dir(root.join(id)).unwrap();
            fs::write(root.join(id).join("video.json"), format!("{id} json")).unwrap();
            fs::write(root.join(id).join("720.mp4"), format!("{id} mp4")).unwrap();
        } else {
            fs::write(root.join(id), format!("{id} imagen")).unwrap();
        }
        fs::write(
            root.join("thumbnails").join(format!("{id}.png")),
            format!("{id} miniatura"),
        )
        .unwrap();
    }

    /// Inodo, tamaño y contenido de cada archivo bajo `root`, por ruta relativa.
    fn files(root: &Path) -> BTreeMap<String, (u64, Vec<u8>)> {
        let mut found = BTreeMap::new();
        let mut pending = vec![root.to_path_buf()];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.file_name().is_some_and(|name| name != LOG_NAME) {
                    let relative = path.strip_prefix(root).unwrap().to_string_lossy().into();
                    let metadata = fs::metadata(&path).unwrap();
                    found.insert(relative, (metadata.ino(), fs::read(&path).unwrap()));
                }
            }
        }
        found
    }

    fn log(root: &Path) -> String {
        fs::read_to_string(root.join(LOG_NAME)).unwrap_or_default()
    }

    #[test]
    fn moves_each_background_to_the_libraries_of_its_profiles() {
        let directory = TempDirectory::new();
        let root = &directory.0;
        for id in [
            "1-habitual.png",
            "2-espera.video",
            "3-ambos.video",
            "4-libre.jpg",
        ] {
            legacy(root, id);
        }
        let before = files(root);
        let profiles = [
            profile(Some("1-habitual.png"), Some("2-espera.video")),
            profile(Some("3-ambos.video"), None),
            profile(None, Some("3-ambos.video")),
        ];
        let summary = migrate(root, Ok(&profiles));
        assert_eq!(
            summary,
            MigrationSummary {
                moved: 4,
                linked: 1,
                failed: 0
            }
        );
        let after = files(root);
        let place = |library: &str, id: &str| format!("{library}/{id}");
        // Cada archivo conserva su inodo y sus bytes en el sitio nuevo.
        for (old, new) in [
            ("1-habitual.png", place("habitual", "1-habitual.png")),
            (
                "2-espera.video/720.mp4",
                place("espera", "2-espera.video/720.mp4"),
            ),
            (
                "3-ambos.video/720.mp4",
                place("espera", "3-ambos.video/720.mp4"),
            ),
            (
                "3-ambos.video/720.mp4",
                place("habitual", "3-ambos.video/720.mp4"),
            ),
            (
                "3-ambos.video/video.json",
                place("habitual", "3-ambos.video/video.json"),
            ),
            ("4-libre.jpg", place("habitual", "4-libre.jpg")),
            (
                "thumbnails/3-ambos.video.png",
                place("habitual/thumbnails", "3-ambos.video.png"),
            ),
            (
                "thumbnails/3-ambos.video.png",
                place("espera/thumbnails", "3-ambos.video.png"),
            ),
            (
                "thumbnails/2-espera.video.png",
                place("espera/thumbnails", "2-espera.video.png"),
            ),
        ] {
            assert_eq!(after.get(&new), before.get(old), "{old} → {new}");
        }
        // Sin copias: los mismos inodos y nada en la raíz salvo el registro.
        let inodes = |map: &BTreeMap<String, (u64, Vec<u8>)>| {
            map.values()
                .map(|(inode, _)| *inode)
                .collect::<std::collections::BTreeSet<_>>()
        };
        assert_eq!(inodes(&after), inodes(&before));
        assert_eq!(after.len(), before.len() + 3);
        let remaining: Vec<_> = fs::read_dir(root)
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        assert_eq!(remaining, ["espera", "habitual", LOG_NAME]);
        let written = log(root);
        assert!(written.contains("Inicio: 4 fondos en la raíz y 3 perfiles"));
        assert!(written.contains("Enlazado 3-ambos.video → habitual"));
        assert!(written.contains("Movido 3-ambos.video → espera"));
        assert!(written.contains("Movido 4-libre.jpg → habitual"));
        assert!(written.contains("Fin: 4 fondos movidos, 1 enlazados y 0 en la raíz"));
        // Repetirla no cambia nada ni vuelve a escribir en el registro.
        assert_eq!(migrate(root, Ok(&profiles)), MigrationSummary::default());
        assert_eq!(files(root), after);
        assert_eq!(log(root), written);
    }

    #[test]
    fn resumes_an_interrupted_migration_without_replacing_anything() {
        let directory = TempDirectory::new();
        let root = &directory.0;
        legacy(root, "1-ambos.video");
        legacy(root, "2-ambos.png");
        let profiles = [
            profile(Some("1-ambos.video"), Some("1-ambos.video")),
            profile(Some("2-ambos.png"), Some("2-ambos.png")),
        ];
        // Corte a mitad del enlace de la carpeta: sólo un archivo en la temporal.
        let partial = root.join("habitual/1-ambos.video.migrando");
        fs::create_dir_all(&partial).unwrap();
        fs::create_dir_all(root.join("habitual/thumbnails")).unwrap();
        fs::hard_link(
            root.join("1-ambos.video/video.json"),
            partial.join("video.json"),
        )
        .unwrap();
        // Corte entre el enlace de la imagen y su `rename` final.
        fs::hard_link(root.join("2-ambos.png"), root.join("habitual/2-ambos.png")).unwrap();
        let before = files(root);
        let summary = migrate(root, Ok(&profiles));
        assert_eq!(
            summary,
            MigrationSummary {
                moved: 2,
                linked: 1,
                failed: 0
            }
        );
        let after = files(root);
        assert!(!root.join("habitual/1-ambos.video.migrando").exists());
        for library in ["habitual", "espera"] {
            assert_eq!(
                after.get(&format!("{library}/1-ambos.video/video.json")),
                before.get("1-ambos.video/video.json")
            );
            assert_eq!(
                after.get(&format!("{library}/1-ambos.video/720.mp4")),
                before.get("1-ambos.video/720.mp4")
            );
            assert_eq!(
                after.get(&format!("{library}/2-ambos.png")),
                before.get("2-ambos.png")
            );
        }
        assert!(!root.join("1-ambos.video").exists() && !root.join("2-ambos.png").exists());
    }

    #[test]
    fn leaves_conflicts_and_unknown_entries_where_they_are() {
        let directory = TempDirectory::new();
        let root = &directory.0;
        legacy(root, "1-repetido.png");
        legacy(root, "2-normal.png");
        fs::create_dir_all(root.join("habitual")).unwrap();
        fs::write(root.join("habitual/1-repetido.png"), b"otro fondo").unwrap();
        fs::write(root.join("thumbnails/huerfana.png"), b"sin fondo").unwrap();
        fs::create_dir_all(root.join("uploads")).unwrap();
        fs::write(root.join("uploads/7.part"), b"subida").unwrap();
        fs::create_dir(root.join("9-a_medias.video.tmp")).unwrap();
        fs::write(root.join("notas.txt"), b"mias").unwrap();
        let summary = migrate(root, Ok(&[]));
        assert_eq!(
            summary,
            MigrationSummary {
                moved: 1,
                linked: 0,
                failed: 1
            }
        );
        // El fondo en conflicto, su miniatura y lo ajeno siguen intactos.
        assert_eq!(
            fs::read(root.join("1-repetido.png")).unwrap(),
            b"1-repetido.png imagen"
        );
        assert_eq!(
            fs::read(root.join("habitual/1-repetido.png")).unwrap(),
            b"otro fondo"
        );
        assert!(root.join("thumbnails/1-repetido.png.png").is_file());
        assert!(root.join("thumbnails/huerfana.png").is_file());
        assert!(root.join("uploads/7.part").is_file());
        assert!(root.join("9-a_medias.video.tmp").is_dir());
        assert!(root.join("notas.txt").is_file());
        assert!(root.join("habitual/2-normal.png").is_file());
        let written = log(root);
        assert!(written.contains("Error: 1-repetido.png: ya existe en habitual"));
        assert!(written.contains("Quedan miniaturas en thumbnails/"));
    }

    #[test]
    fn does_not_migrate_without_readable_profiles() {
        let directory = TempDirectory::new();
        let root = &directory.0;
        legacy(root, "1-fondo.png");
        let before = files(root);
        let summary = migrate(root, Err("JSON inválido".into()));
        assert_eq!(summary.failed, 1);
        assert_eq!(files(root), before);
        assert!(log(root).contains("no se pudieron leer los perfiles (JSON inválido)"));
        // Una biblioteca nueva, sin fondos en la raíz, no deja registro.
        let empty = TempDirectory::new();
        assert_eq!(migrate(&empty.0, Ok(&[])), MigrationSummary::default());
        assert!(!empty.0.join(LOG_NAME).exists());
    }

    #[test]
    fn formats_log_dates_in_utc() {
        assert_eq!(utc_timestamp(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc_timestamp(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(
            utc_timestamp(1_792_195_200 + 3_725),
            "2026-10-17 01:02:05 UTC"
        );
    }

    /// Migra una copia de una biblioteca real: `MASKI_MIGRATION_LIBRARY` es la
    /// copia de `backgrounds/` y `MASKI_MIGRATION_PROFILES`, la de
    /// `profiles.json`. Comprueba que no se pierde ni se copia nada.
    #[test]
    #[ignore = "necesita una copia de una biblioteca real"]
    fn migrates_a_copy_of_a_real_library() {
        let root = PathBuf::from(std::env::var("MASKI_MIGRATION_LIBRARY").unwrap());
        let store: crate::preferences::PreferencesStore = serde_json::from_slice(
            &fs::read(std::env::var("MASKI_MIGRATION_PROFILES").unwrap()).unwrap(),
        )
        .unwrap();
        let before = files(&root);
        let bytes = |map: &BTreeMap<String, (u64, Vec<u8>)>| {
            map.values()
                .map(|(inode, data)| (*inode, data.len()))
                .collect::<BTreeMap<_, _>>()
        };
        let summary = migrate(&root, Ok(&store.profiles));
        let after = files(&root);
        println!("{summary:?}");
        println!("{}", log(&root));
        assert_eq!(summary.failed, 0);
        // Los mismos inodos con los mismos bytes: nada perdido ni copiado.
        assert_eq!(bytes(&after), bytes(&before));
        for (path, (inode, data)) in &before {
            assert!(
                after
                    .values()
                    .any(|(new_inode, new_data)| new_inode == inode && new_data == data),
                "{path}"
            );
        }
        for profile in &store.profiles {
            for (id, library) in [
                (&profile.background_id, BackgroundLibrary::Background),
                (&profile.standby_background_id, BackgroundLibrary::Standby),
            ] {
                if let Some(id) = id {
                    assert!(
                        root.join(library.folder()).join(id).exists(),
                        "{} de «{}» no está en {}",
                        id,
                        profile.name,
                        library.folder()
                    );
                }
            }
        }
        assert!(
            !fs::read_dir(&root)
                .unwrap()
                .flatten()
                .any(|entry| is_background(&entry.path()))
        );
        assert_eq!(
            migrate(&root, Ok(&store.profiles)),
            MigrationSummary::default()
        );
        assert_eq!(files(&root), after);
    }
}
