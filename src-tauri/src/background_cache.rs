use image::{DynamicImage, ImageDecoder, RgbaImage};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 16;

/// Los archivos importados son inmutables; eliminar un fondo invalida su
/// entrada. Se indexa por ruta: cada biblioteca tiene sus ids. Los ajustes
/// prestan el mismo Arc, que reconoce la caché del compositor.
#[derive(Default)]
pub(crate) struct BackgroundCache {
    entries: VecDeque<(PathBuf, Arc<RgbaImage>)>,
    bytes: usize,
}

pub(crate) fn safe_background_id(id: &str) -> Result<&str, String> {
    Path::new(id)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| *name == id && !id.contains('\\'))
        .ok_or_else(|| "El identificador del fondo no es válido".into())
}

pub(crate) fn decode_background(path: &Path) -> Result<RgbaImage, String> {
    let reader = image::ImageReader::open(path)
        .map_err(|error| format!("No se pudo abrir el fondo: {error}"))?
        .with_guessed_format()
        .map_err(|error| format!("No se pudo identificar el fondo: {error}"))?;
    decode_reader(reader)
}

pub(crate) fn decode_background_bytes(bytes: &[u8]) -> Result<RgbaImage, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|error| format!("No se pudo identificar el fondo: {error}"))?;
    decode_reader(reader)
}

fn decode_reader<R: std::io::BufRead + std::io::Seek>(
    mut reader: image::ImageReader<R>,
) -> Result<RgbaImage, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(MAX_CACHE_BYTES as u64);
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|error| format!("No se pudo leer el fondo: {error}"))?;
    let (width, height) = decoder.dimensions();
    if width == 0
        || height == 0
        || u64::from(width) * u64::from(height) * 4 > MAX_CACHE_BYTES as u64
    {
        return Err("La imagen decodificada tiene dimensiones inválidas o supera 128 MiB".into());
    }
    DynamicImage::from_decoder(decoder)
        .map(|image| image.to_rgba8())
        .map_err(|error| format!("No se pudo decodificar el fondo: {error}"))
}

impl BackgroundCache {
    pub(crate) fn load(&mut self, directory: &Path, id: &str) -> Result<Arc<RgbaImage>, String> {
        let path = directory.join(safe_background_id(id)?);
        if let Some(position) = self.entries.iter().position(|(key, _)| *key == path) {
            let entry = self.entries.remove(position).expect("posición comprobada");
            let image = Arc::clone(&entry.1);
            self.entries.push_back(entry);
            return Ok(image);
        }
        let image = Arc::new(decode_background(&path)?);
        let bytes = image.as_raw().len();
        while !self.entries.is_empty()
            && (self.bytes + bytes > MAX_CACHE_BYTES || self.entries.len() >= MAX_CACHE_ENTRIES)
        {
            let (_, evicted) = self.entries.pop_front().expect("caché no vacía");
            self.bytes -= evicted.as_raw().len();
        }
        self.bytes += bytes;
        self.entries.push_back((path, Arc::clone(&image)));
        Ok(image)
    }

    pub(crate) fn invalidate(&mut self, directory: &Path, id: &str) {
        let path = directory.join(id);
        if let Some(position) = self.entries.iter().position(|(key, _)| *key == path) {
            let (_, image) = self.entries.remove(position).expect("posición comprobada");
            self.bytes -= image.as_raw().len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
    struct TempDirectory(std::path::PathBuf);
    impl TempDirectory {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!(
                "maski-cache-{}-{}",
                std::process::id(),
                NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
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

    #[test]
    fn caches_by_id_and_invalidation_preserves_active_readers() {
        let directory = TempDirectory::new();
        let path = directory.0.join("fondo.png");
        RgbaImage::from_pixel(2, 2, Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();
        let mut cache = BackgroundCache::default();
        let first = cache.load(&directory.0, "fondo.png").unwrap();
        // No vuelve a tocar disco para cada slider.
        fs::remove_file(&path).unwrap();
        let second = cache.load(&directory.0, "fondo.png").unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        cache.invalidate(&directory.0, "fondo.png");
        assert!(cache.load(&directory.0, "fondo.png").is_err());
        RgbaImage::from_pixel(2, 2, Rgba([7, 8, 9, 255]))
            .save(&path)
            .unwrap();
        let replaced = cache.load(&directory.0, "fondo.png").unwrap();
        assert!(!Arc::ptr_eq(&first, &replaced));
        assert_eq!(first.get_pixel(0, 0).0, [1, 2, 3, 255]);
        assert_eq!(replaced.get_pixel(0, 0).0, [7, 8, 9, 255]);
    }

    #[test]
    fn keeps_the_same_id_of_each_library_apart() {
        let directory = TempDirectory::new();
        let (habitual, standby) = (directory.0.join("habitual"), directory.0.join("espera"));
        for (library, value) in [(&habitual, 1), (&standby, 2)] {
            fs::create_dir_all(library).unwrap();
            RgbaImage::from_pixel(1, 1, Rgba([value, 0, 0, 255]))
                .save(library.join("fondo.png"))
                .unwrap();
        }
        let mut cache = BackgroundCache::default();
        let background = cache.load(&habitual, "fondo.png").unwrap();
        let standby_image = cache.load(&standby, "fondo.png").unwrap();
        assert_eq!(background.get_pixel(0, 0).0[0], 1);
        assert_eq!(standby_image.get_pixel(0, 0).0[0], 2);
        // Borrar el de espera no retira el habitual de la caché.
        fs::remove_file(standby.join("fondo.png")).unwrap();
        cache.invalidate(&standby, "fondo.png");
        assert!(cache.load(&standby, "fondo.png").is_err());
        assert!(Arc::ptr_eq(
            &background,
            &cache.load(&habitual, "fondo.png").unwrap()
        ));
    }

    #[test]
    fn evicts_the_least_recently_used_image_and_rejects_invalid_inputs() {
        let directory = TempDirectory::new();
        let mut cache = BackgroundCache::default();
        for i in 0..MAX_CACHE_ENTRIES {
            let id = format!("{i}.png");
            RgbaImage::from_pixel(1, 1, Rgba([i as u8, 0, 0, 255]))
                .save(directory.0.join(&id))
                .unwrap();
            cache.load(&directory.0, &id).unwrap();
        }
        cache.load(&directory.0, "0.png").unwrap();
        RgbaImage::from_pixel(1, 1, Rgba([255; 4]))
            .save(directory.0.join("next.png"))
            .unwrap();
        cache.load(&directory.0, "next.png").unwrap();
        assert!(
            cache
                .entries
                .iter()
                .any(|(path, _)| *path == directory.0.join("0.png"))
        );
        assert!(
            !cache
                .entries
                .iter()
                .any(|(path, _)| *path == directory.0.join("1.png"))
        );
        assert_eq!(cache.bytes, MAX_CACHE_ENTRIES * 4);
        for id in [
            "",
            ".",
            "..",
            "../fondo.png",
            "dir/fondo.png",
            "dir\\fondo.png",
            "/tmp/fondo.png",
        ] {
            assert!(cache.load(&directory.0, id).is_err());
        }
        fs::write(directory.0.join("corrupto.png"), b"no es una imagen").unwrap();
        assert!(cache.load(&directory.0, "corrupto.png").is_err());
        RgbaImage::new(8193, 1)
            .save(directory.0.join("enorme.png"))
            .unwrap();
        assert!(cache.load(&directory.0, "enorme.png").is_err());
    }
}
