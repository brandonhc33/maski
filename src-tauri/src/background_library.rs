use crate::{
    background_cache::{decode_background, decode_background_bytes, safe_background_id},
    background_video::{VideoManifest, VideoSource},
    resize::RgbaResizer,
    types::{BackgroundAsset, BackgroundKind, BackgroundVideoVariant},
    video_import,
};
use image::RgbaImage;
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

pub(crate) const MAX_BACKGROUND_BYTES: usize = 12 * 1024 * 1024;
const THUMBNAIL_SIZE: (u32, u32) = (320, 180);

/// Biblioteca de cada uso: la del fondo habitual y la del fondo de espera no
/// comparten archivos, y cada id de un perfil se busca sólo en la suya.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum BackgroundLibrary {
    Background,
    Standby,
}

impl BackgroundLibrary {
    /// Carpeta dentro de `backgrounds/`, con sus propias miniaturas.
    pub(crate) fn folder(self) -> &'static str {
        match self {
            Self::Background => "habitual",
            Self::Standby => "espera",
        }
    }

    /// Valor de la cabecera de una importación de imagen, igual que en JSON.
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        match value {
            "background" => Ok(Self::Background),
            "standby" => Ok(Self::Standby),
            _ => Err("La biblioteca de fondos no es válida".into()),
        }
    }
}

/// Fondos que lista una carpeta: imágenes y carpetas `.video`.
pub(crate) fn is_background(path: &Path) -> bool {
    (path.is_dir() && path.extension().is_some_and(|ext| ext == "video"))
        || (path.is_file()
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("png" | "jpg" | "jpeg" | "webp")
            ))
}

/// `backgrounds/`: las dos bibliotecas, las subidas de video en curso y el
/// registro de la migración.
pub(crate) fn root(app: &AppHandle) -> Result<PathBuf, String> {
    let root = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("No se pudo resolver el directorio de Maski: {error}"))?
        .join("backgrounds");
    fs::create_dir_all(&root)
        .map_err(|error| format!("No se pudo crear la biblioteca de fondos: {error}"))?;
    Ok(root)
}

pub(crate) fn library_directory(
    root: &Path,
    library: BackgroundLibrary,
) -> Result<PathBuf, String> {
    let directory = root.join(library.folder());
    fs::create_dir_all(directory.join("thumbnails"))
        .map_err(|error| format!("No se pudo crear la biblioteca de fondos: {error}"))?;
    Ok(directory)
}

pub(crate) fn directory(app: &AppHandle, library: BackgroundLibrary) -> Result<PathBuf, String> {
    library_directory(&root(app)?, library)
}

fn image_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else {
        None
    }
}

/// Bytes del nombre original: el id (`<timestamp>-<nombre>.webp`) y su miniatura
/// temporal (`.png.tmp`) deben caber en los 255 bytes de NAME_MAX.
const MAX_STEM_BYTES: usize = 160;

fn safe_file_stem(file_name: &str) -> String {
    let stem = Path::new(file_name)
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("fondo");
    // Conserva letras y números Unicode, y los diacríticos combinantes de los
    // nombres NFD, para mostrar «café» o «ñandú» tal como se importaron.
    let mut safe = String::new();
    for character in stem.chars().take(80) {
        let character = if character.is_alphanumeric()
            || matches!(character, '-' | '_' | '\u{300}'..='\u{36f}')
        {
            character
        } else {
            '_'
        };
        if safe.len() + character.len_utf8() > MAX_STEM_BYTES {
            break;
        }
        safe.push(character);
    }
    if safe.is_empty() {
        "fondo".into()
    } else {
        safe
    }
}

fn thumbnail_path(directory: &Path, id: &str) -> PathBuf {
    directory.join("thumbnails").join(format!("{id}.png"))
}

fn write_thumbnail(directory: &Path, id: &str, image: &RgbaImage) -> Result<PathBuf, String> {
    fs::create_dir_all(directory.join("thumbnails"))
        .map_err(|error| format!("No se pudo preparar la miniatura: {error}"))?;
    let mut pixels = vec![0; THUMBNAIL_SIZE.0 as usize * THUMBNAIL_SIZE.1 as usize * 4];
    RgbaResizer::default().cover_into(
        image.as_raw(),
        (image.width(), image.height()),
        &mut pixels,
        THUMBNAIL_SIZE,
    )?;
    let thumbnail = RgbaImage::from_raw(THUMBNAIL_SIZE.0, THUMBNAIL_SIZE.1, pixels)
        .ok_or("No se pudo generar la miniatura")?;
    let path = thumbnail_path(directory, id);
    let temporary = path.with_extension("png.tmp");
    let result = thumbnail
        .save_with_format(&temporary, image::ImageFormat::Png)
        .map_err(|error| format!("No se pudo guardar la miniatura: {error}"))
        .and_then(|()| {
            fs::rename(&temporary, &path)
                .map_err(|error| format!("No se pudo publicar la miniatura: {error}"))
        });
    if let Err(error) = result {
        let _ = fs::remove_file(temporary);
        return Err(error);
    }
    Ok(path)
}

fn asset(directory: &Path, id: &str, thumbnail: &Path) -> BackgroundAsset {
    let stored_stem = Path::new(id)
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy();
    let name = stored_stem
        .split_once('-')
        .map(|(_, original)| original)
        .unwrap_or(&stored_stem)
        .replace('_', " ");
    debug_assert!(thumbnail.starts_with(directory.join("thumbnails")));
    BackgroundAsset {
        id: id.into(),
        name,
        thumbnail_path: thumbnail.to_string_lossy().into_owned(),
        video_variants: Vec::new(),
        kind: BackgroundKind::Image,
        video_heights: Vec::new(),
        duration_seconds: None,
    }
}

/// Nombres puestos a mano, por id. El id no cambia: es el del archivo, y lo
/// usan los perfiles y los fondos fijados.
const NAMES: &str = "names.json";
const MAX_NAME_CHARS: usize = 80;

fn read_names(directory: &Path) -> Result<BTreeMap<String, String>, String> {
    match fs::read(directory.join(NAMES)) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("Los nombres de los fondos están dañados: {error}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(error) => Err(format!(
            "No se pudieron leer los nombres de los fondos: {error}"
        )),
    }
}

fn write_names(directory: &Path, names: &BTreeMap<String, String>) -> Result<(), String> {
    let temporary = directory.join(format!("{NAMES}.tmp"));
    serde_json::to_vec_pretty(names)
        .map_err(std::io::Error::other)
        .and_then(|bytes| fs::write(&temporary, bytes))
        .and_then(|()| fs::rename(&temporary, directory.join(NAMES)))
        .map_err(|error| {
            let _ = fs::remove_file(&temporary);
            format!("No se pudo guardar el nombre del fondo: {error}")
        })
}

/// Cambia el nombre que se muestra y lo devuelve como quedó.
pub(crate) fn rename(directory: &Path, id: &str, name: &str) -> Result<String, String> {
    let id = safe_background_id(id)?;
    if !is_background(&directory.join(id)) {
        return Err("Ese fondo ya no está en la biblioteca".into());
    }
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("Escribe un nombre para el fondo".into());
    }
    if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return Err(format!(
            "El nombre admite hasta {MAX_NAME_CHARS} caracteres"
        ));
    }
    let mut names = read_names(directory)?;
    names.insert(id.into(), name.clone());
    write_names(directory, &names)?;
    Ok(name)
}

pub(crate) fn list(directory: &Path) -> Result<Vec<BackgroundAsset>, String> {
    let mut assets = list_files(directory)?;
    match read_names(directory) {
        Ok(mut names) => {
            for asset in &mut assets {
                if let Some(name) = names.remove(&asset.id) {
                    asset.name = name;
                }
            }
        }
        // Se ven con el nombre de su archivo.
        Err(error) => crate::diagnostics::record_error(&error),
    }
    Ok(assets)
}

fn list_files(directory: &Path) -> Result<Vec<BackgroundAsset>, String> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .map_err(|error| format!("No se pudo abrir la biblioteca de fondos: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| is_background(path))
        .collect();
    paths.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    let mut assets = Vec::new();
    for path in paths {
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.is_dir() {
            match video_asset(directory, id) {
                Ok(asset) => assets.push(asset),
                Err(error) => crate::diagnostics::record_error(&format!("Video de {id}: {error}")),
            }
            continue;
        }
        let thumbnail = thumbnail_path(directory, id);
        let prepared = if thumbnail.is_file() {
            Ok(thumbnail)
        } else {
            decode_background(&path).and_then(|image| write_thumbnail(directory, id, &image))
        };
        match prepared {
            Ok(thumbnail) => assets.push(asset(directory, id, &thumbnail)),
            Err(error) => crate::diagnostics::record_error(&format!("Miniatura de {id}: {error}")),
        }
    }
    Ok(assets)
}

pub(crate) fn save(
    directory: &Path,
    file_name: &str,
    bytes: &[u8],
) -> Result<BackgroundAsset, String> {
    if bytes.is_empty() || bytes.len() > MAX_BACKGROUND_BYTES {
        return Err("La imagen debe pesar entre 1 byte y 12 MB".into());
    }
    let extension = image_extension(bytes).ok_or("Formato no válido. Usa PNG, JPEG o WebP")?;
    let image = decode_background_bytes(bytes)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("No se pudo generar el identificador: {error}"))?
        .as_nanos();
    let id = format!(
        "{timestamp}{:06}-{}.{}",
        NEXT.fetch_add(1, Ordering::Relaxed),
        safe_file_stem(file_name),
        extension
    );
    let path = directory.join(&id);
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|error| format!("No se pudo copiar la imagen a Maski: {error}"))?;
    let result = file
        .write_all(bytes)
        .map_err(|error| format!("No se pudo copiar la imagen a Maski: {error}"))
        .and_then(|()| write_thumbnail(directory, &id, &image));
    match result {
        Ok(thumbnail) => Ok(asset(directory, &id, &thumbnail)),
        Err(error) => {
            let _ = fs::remove_file(path);
            Err(error)
        }
    }
}

pub(crate) fn delete(directory: &Path, id: &str) -> Result<(), String> {
    let id = safe_background_id(id)?;
    let path = directory.join(id);
    if path.extension().is_some_and(|ext| ext == "video") {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
    .map_err(|error| format!("No se pudo eliminar el fondo: {error}"))?;
    if let Err(error) = fs::remove_file(thumbnail_path(directory, id))
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::diagnostics::record_error(&format!(
            "No se pudo eliminar la miniatura de {id}: {error}"
        ));
    }
    // El fondo ya no está: un nombre que sobra no es un fallo al eliminarlo.
    if let Err(error) = read_names(directory).and_then(|mut names| {
        names
            .remove(id)
            .map_or(Ok(()), |_| write_names(directory, &names))
    }) {
        crate::diagnostics::record_error(&error);
    }
    Ok(())
}

/// Prepara el video sin bloquear las operaciones de la biblioteca. La carpeta
/// temporal sólo se publica con el mutex tomado en el comando.
pub(crate) fn prepare_video(
    directory: &Path,
    file_name: &str,
    upload: &Path,
    progress: impl FnMut(f64),
) -> Result<(String, PathBuf, BackgroundAsset), String> {
    let probe = video_import::probe(upload)?;
    video_import::validate(&probe)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| format!("No se pudo generar el identificador: {error}"))?
        .as_nanos();
    let id = format!(
        "{timestamp}{:06}-{}.video",
        NEXT.fetch_add(1, Ordering::Relaxed),
        safe_file_stem(file_name)
    );
    let temporary = directory.join(format!("{id}.tmp"));
    fs::create_dir(&temporary).map_err(|error| format!("No se pudo preparar el video: {error}"))?;
    let result = (|| {
        let manifest = video_import::normalize(upload, &temporary, &probe, progress)?;
        fs::write(
            temporary.join("video.json"),
            serde_json::to_vec(&manifest).map_err(|error| error.to_string())?,
        )
        .map_err(|error| format!("No se pudo guardar el manifiesto: {error}"))?;
        let first = &manifest.variants[0];
        let frame =
            video_import::first_frame(&temporary.join(&first.file), first.width, first.height)?;
        let thumbnail = write_thumbnail(directory, &id, &frame)?;
        Ok(video_metadata(asset(directory, &id, &thumbnail), &manifest))
    })();
    match result {
        Ok(asset) => Ok((id, temporary, asset)),
        Err(error) => {
            let _ = fs::remove_dir_all(temporary);
            let _ = fs::remove_file(thumbnail_path(directory, &id));
            Err(error)
        }
    }
}

fn video_metadata(mut asset: BackgroundAsset, manifest: &VideoManifest) -> BackgroundAsset {
    asset.kind = BackgroundKind::Video;
    asset.video_variants = manifest
        .variants
        .iter()
        .map(|variant| BackgroundVideoVariant {
            resolution: variant
                .file
                .strip_suffix(".mp4")
                .unwrap_or(&variant.file)
                .to_string(),
            width: variant.width,
            height: variant.height,
        })
        .collect();
    // Las opciones describen las cajas máximas, también en videos verticales.
    asset.video_heights = manifest
        .variants
        .iter()
        .map(|variant| match variant.file.as_str() {
            "720.mp4" => 720,
            "1080.mp4" => 1080,
            _ => variant.height,
        })
        .collect();
    asset.video_heights.sort_unstable();
    asset.video_heights.dedup();
    asset.duration_seconds = Some(manifest.duration_seconds);
    asset
}

fn video_asset(directory: &Path, id: &str) -> Result<BackgroundAsset, String> {
    let path = directory.join(id);
    let source = VideoSource::load(&path)?;
    let manifest: VideoManifest = serde_json::from_slice(
        &fs::read(path.join("video.json")).map_err(|error| error.to_string())?,
    )
    .map_err(|error| error.to_string())?;
    let thumbnail = thumbnail_path(directory, id);
    if !thumbnail.is_file() {
        let first = source.variant_for(0);
        // El tamaño del primer frame conserva su proporción para el cover.
        let dimensions = manifest
            .variants
            .iter()
            .find(|variant| path.join(&variant.file) == first.path)
            .ok_or("Falta la variante de la miniatura")?;
        let frame = video_import::first_frame(&first.path, dimensions.width, dimensions.height)?;
        write_thumbnail(directory, id, &frame)?;
    }
    Ok(video_metadata(asset(directory, id, &thumbnail), &manifest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, Rgba};
    use std::io::Cursor;

    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "maski-library-{}-{}",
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

    fn png() -> Vec<u8> {
        let image =
            RgbaImage::from_fn(4, 4, |x, y| Rgba([(x * 50) as u8, (y * 50) as u8, 30, 255]));
        let mut bytes = Cursor::new(Vec::new());
        DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        bytes.into_inner()
    }

    #[test]
    fn imports_lists_regenerates_and_deletes_video_directories() {
        use crate::background_video::tests::{ffmpeg_available, write_test_video};
        if !ffmpeg_available() {
            return;
        }
        let directory = TempDirectory::new();
        let original = directory.0.join("original.mp4");
        write_test_video(&original, 64, 36, 30, 12);
        let (id, temporary, saved) =
            prepare_video(&directory.0, "mi video.mp4", &original, |_| {}).unwrap();
        assert!(list(&directory.0).unwrap().is_empty());
        fs::rename(temporary, directory.0.join(&id)).unwrap();
        let assets = list(&directory.0).unwrap();
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].name, "mi video");
        assert!(matches!(assets[0].kind, BackgroundKind::Video));
        assert_eq!(assets[0].video_heights, [720]);
        assert_eq!(assets[0].video_variants[0].resolution, "720");
        assert_eq!(
            (
                assets[0].video_variants[0].width,
                assets[0].video_variants[0].height
            ),
            (64, 36)
        );
        assert!((assets[0].duration_seconds.unwrap() - 0.4).abs() < 0.05);
        fs::remove_file(&saved.thumbnail_path).unwrap();
        assert_eq!(list(&directory.0).unwrap().len(), 1);
        let thumbnail = image::open(&saved.thumbnail_path).unwrap();
        assert_eq!((thumbnail.width(), thumbnail.height()), THUMBNAIL_SIZE);
        delete(&directory.0, &id).unwrap();
        assert!(!directory.0.join(id).exists());
        assert!(!Path::new(&saved.thumbnail_path).exists());
        assert!(original.exists());
        assert!(
            prepare_video(
                &directory.0,
                "corrupto.mp4",
                &original.with_extension("missing"),
                |_| {}
            )
            .is_err()
        );
        assert!(list(&directory.0).unwrap().is_empty());
        // Un fallo al publicar la miniatura retira también las variantes.
        fs::remove_dir_all(directory.0.join("thumbnails")).unwrap();
        fs::write(directory.0.join("thumbnails"), b"bloquea la carpeta").unwrap();
        assert!(prepare_video(&directory.0, "fallido.mp4", &original, |_| {}).is_err());
        assert!(
            !fs::read_dir(&directory.0)
                .unwrap()
                .flatten()
                .any(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"))
        );
        assert!(original.exists());
    }

    #[test]
    fn import_keeps_original_and_serves_a_thumbnail_path_without_base64() {
        let directory = TempDirectory::new();
        let bytes = png();
        let saved = save(&directory.0, "mi fondo.png", &bytes).unwrap();
        assert_eq!(saved.name, "mi fondo");
        assert_eq!(fs::read(directory.0.join(&saved.id)).unwrap(), bytes);
        let thumbnail = image::open(&saved.thumbnail_path).unwrap();
        assert_eq!((thumbnail.width(), thumbnail.height()), THUMBNAIL_SIZE);
        let json = serde_json::to_value(&saved).unwrap();
        assert!(json.get("thumbnailPath").is_some());
        assert!(json.get("dataUrl").is_none());
        let again = save(&directory.0, "mi fondo.png", &bytes).unwrap();
        assert_ne!(saved.id, again.id);
        assert_eq!(list(&directory.0).unwrap().len(), 2);
        delete(&directory.0, &saved.id).unwrap();
        assert!(!directory.0.join(&saved.id).exists());
        assert!(!Path::new(&saved.thumbnail_path).exists());
    }

    #[test]
    fn keeps_accented_names_and_bounds_identifiers() {
        let directory = TempDirectory::new();
        let saved = save(&directory.0, "fondo con espacios ñandú.png", &png()).unwrap();
        assert!(saved.id.ends_with("-fondo_con_espacios_ñandú.png"));
        assert_eq!(saved.name, "fondo con espacios ñandú");
        assert_eq!(safe_file_stem("cafe\u{301} árbol.jpg"), "cafe\u{301}_árbol");
        assert_eq!(safe_file_stem("../a/b:c?.png"), "b_c_");
        assert_eq!(safe_file_stem("..."), "__");
        assert_eq!(safe_file_stem(".png"), "_png");
        let long = safe_file_stem(&format!("{}.png", "ñ".repeat(200)));
        assert_eq!(long.chars().count(), 80);
        let wide = safe_file_stem(&format!("{}.png", "漢".repeat(80)));
        assert_eq!(wide, "漢".repeat(MAX_STEM_BYTES / 3));
        let longest = save(&directory.0, &format!("{}.webp", "ñ".repeat(200)), &png()).unwrap();
        assert!(Path::new(&longest.thumbnail_path).is_file());
        assert!(format!("{}.png.tmp", longest.id).len() <= 255);
    }

    #[test]
    fn renaming_changes_only_the_shown_name_and_goes_with_the_background() {
        let directory = TempDirectory::new();
        let first = save(&directory.0, "gemini_generated_image_1.png", &png()).unwrap();
        let second = save(&directory.0, "playa.png", &png()).unwrap();
        let name_of = |id: &str| {
            let assets = list(&directory.0).unwrap();
            assets
                .into_iter()
                .find(|asset| asset.id == id)
                .unwrap()
                .name
        };
        assert_eq!(
            rename(&directory.0, &first.id, "  Oficina   Zen ✨ ").unwrap(),
            "Oficina Zen ✨"
        );
        assert_eq!(name_of(&first.id), "Oficina Zen ✨");
        assert_eq!(name_of(&second.id), "playa");
        assert!(directory.0.join(&first.id).is_file());
        for name in ["", "   ", "\u{7}", &"a".repeat(MAX_NAME_CHARS + 1)] {
            assert!(rename(&directory.0, &first.id, name).is_err(), "{name:?}");
        }
        assert!(rename(&directory.0, "falta.png", "Otro").is_err());
        assert!(rename(&directory.0, "../playa.png", "Otro").is_err());
        assert_eq!(name_of(&first.id), "Oficina Zen ✨");

        delete(&directory.0, &first.id).unwrap();
        assert!(read_names(&directory.0).unwrap().is_empty());
        // Con el archivo dañado se listan con el nombre del suyo.
        fs::write(directory.0.join(NAMES), b"{").unwrap();
        assert_eq!(name_of(&second.id), "playa");
    }

    #[test]
    fn migrates_legacy_thumbnails_once_without_changing_identifiers_or_originals() {
        let directory = TempDirectory::new();
        let path = directory.0.join("123-antiguo.png");
        let bytes = png();
        fs::write(&path, &bytes).unwrap();
        let first = list(&directory.0).unwrap();
        assert_eq!(first[0].id, "123-antiguo.png");
        assert_eq!(fs::read(&path).unwrap(), bytes);
        let thumbnail = fs::read(&first[0].thumbnail_path).unwrap();
        // Si existe miniatura, listar no relee ni decodifica la imagen completa.
        fs::write(&path, b"corrupto fuera de Maski").unwrap();
        let second = list(&directory.0).unwrap();
        assert_eq!(second[0].thumbnail_path, first[0].thumbnail_path);
        assert_eq!(fs::read(&second[0].thumbnail_path).unwrap(), thumbnail);
        fs::write(directory.0.join("invalido.png"), b"imagen corrupta").unwrap();
        assert_eq!(list(&directory.0).unwrap().len(), 1);
        assert!(directory.0.join("invalido.png").is_file());
        assert!(delete(&directory.0, "../invalido.png").is_err());
    }

    #[test]
    fn failed_imports_do_not_leave_originals_or_partial_thumbnails() {
        let directory = TempDirectory::new();
        for bytes in [
            Vec::new(),
            b"gif89a".to_vec(),
            b"\x89PNG\r\n\x1a\ncorrupto".to_vec(),
        ] {
            assert!(save(&directory.0, "fondo.png", &bytes).is_err());
            assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 0);
        }
        fs::write(directory.0.join("thumbnails"), b"bloquea la carpeta").unwrap();
        assert!(save(&directory.0, "fondo.png", &png()).is_err());
        assert_eq!(fs::read_dir(&directory.0).unwrap().count(), 1);
    }

    #[test]
    fn each_library_lists_saves_and_deletes_only_its_own_backgrounds() {
        let root = TempDirectory::new();
        let habitual = library_directory(&root.0, BackgroundLibrary::Background).unwrap();
        let standby = library_directory(&root.0, BackgroundLibrary::Standby).unwrap();
        assert_eq!(habitual, root.0.join("habitual"));
        assert_eq!(standby, root.0.join("espera"));
        assert!(standby.join("thumbnails").is_dir());
        let ids = |directory: &Path| {
            list(directory)
                .unwrap()
                .into_iter()
                .map(|asset| asset.id)
                .collect::<Vec<_>>()
        };
        let background = save(&habitual, "habitual.png", &png()).unwrap();
        let waiting = save(&standby, "espera.png", &png()).unwrap();
        assert_eq!(ids(&habitual), std::slice::from_ref(&background.id));
        assert_eq!(ids(&standby), std::slice::from_ref(&waiting.id));
        // Cada miniatura queda en las de su biblioteca, dentro del ámbito de assets.
        assert!(Path::new(&background.thumbnail_path).starts_with(habitual.join("thumbnails")));
        assert!(Path::new(&waiting.thumbnail_path).starts_with(standby.join("thumbnails")));
        // Un id de la otra biblioteca no existe para ésta.
        assert!(delete(&standby, &background.id).is_err());
        assert!(habitual.join(&background.id).is_file());
        // El mismo archivo importado en las dos da copias independientes.
        let bytes = fs::read(habitual.join(&background.id)).unwrap();
        let copy = save(&standby, "habitual.png", &bytes).unwrap();
        delete(&habitual, &background.id).unwrap();
        assert!(ids(&habitual).is_empty());
        assert_eq!(ids(&standby), [copy.id.clone(), waiting.id]);
        assert_eq!(fs::read(standby.join(&copy.id)).unwrap(), bytes);
        assert!(Path::new(&copy.thumbnail_path).is_file());
        assert_eq!(
            BackgroundLibrary::parse("standby"),
            Ok(BackgroundLibrary::Standby)
        );
        assert!(BackgroundLibrary::parse("../espera").is_err());
    }
}
