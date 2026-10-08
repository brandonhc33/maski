use crate::{
    background_cache::{decode_background, decode_background_bytes, safe_background_id},
    resize::RgbaResizer,
    types::BackgroundAsset,
};
use image::RgbaImage;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

pub(crate) const MAX_BACKGROUND_BYTES: usize = 12 * 1024 * 1024;
const THUMBNAIL_SIZE: (u32, u32) = (320, 180);

pub(crate) fn directory(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("No se pudo resolver el directorio de Maski: {error}"))?
        .join("backgrounds");
    fs::create_dir_all(directory.join("thumbnails"))
        .map_err(|error| format!("No se pudo crear la biblioteca de fondos: {error}"))?;
    Ok(directory)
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
    }
}

pub(crate) fn list(directory: &Path) -> Result<Vec<BackgroundAsset>, String> {
    let mut paths: Vec<_> = fs::read_dir(directory)
        .map_err(|error| format!("No se pudo abrir la biblioteca de fondos: {error}"))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && matches!(
                    path.extension().and_then(|ext| ext.to_str()),
                    Some("png" | "jpg" | "jpeg" | "webp")
                )
        })
        .collect();
    paths.sort_by(|left, right| right.file_name().cmp(&left.file_name()));
    let mut assets = Vec::new();
    for path in paths {
        let Some(id) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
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
    fs::remove_file(directory.join(id))
        .map_err(|error| format!("No se pudo eliminar la imagen: {error}"))?;
    if let Err(error) = fs::remove_file(thumbnail_path(directory, id))
        && error.kind() != std::io::ErrorKind::NotFound
    {
        crate::diagnostics::record_error(&format!(
            "No se pudo eliminar la miniatura de {id}: {error}"
        ));
    }
    Ok(())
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
}
