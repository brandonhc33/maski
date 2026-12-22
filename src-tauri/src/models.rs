use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::OnceLock,
};
use tauri::{AppHandle, Manager};

static MODELS_DIRECTORY: OnceLock<PathBuf> = OnceLock::new();
const REGISTRY: &str = include_str!("../../models/registry.json");

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelDescriptor {
    pub id: String,
    pub name: String,
    pub family: String,
    pub variant: String,
    pub precision: String,
    pub file: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub license: String,
    pub source: String,
    pub download_url: String,
    pub recommended_for: String,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub active: bool,
    #[serde(default = "default_true")]
    pub compatible: bool,
    #[serde(default)]
    pub unavailable_reason: Option<String>,
    /// Modelos publicados como ZIP: `downloadUrl`, `sizeBytes` y `sha256` se
    /// refieren al ZIP y `file` es el ONNX extraído junto a sus pesos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive: Option<ArchiveSpec>,
    /// Entrada fija, propia o de su familia: la calidad del perfil no la cambia.
    #[serde(default)]
    pub fixed_input: Option<[usize; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArchiveSpec {
    pub files: Vec<ArchiveFile>,
}

/// Archivo declarado dentro del ZIP y el nombre con el que se instala.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveFile {
    pub path: String,
    pub file: String,
    pub size_bytes: u64,
    pub sha256: String,
}

impl ModelDescriptor {
    /// Archivos que deben estar juntos: ONNX Runtime busca los pesos externos
    /// junto al modelo.
    pub fn installed_files(&self) -> Vec<&str> {
        match &self.archive {
            Some(archive) => archive
                .files
                .iter()
                .map(|entry| entry.file.as_str())
                .collect(),
            None => vec![self.file.as_str()],
        }
    }

    fn installed_in(&self, directory: &Path) -> bool {
        self.installed_files()
            .iter()
            .all(|file| directory.join(file).is_file())
    }
}

/// Sólo nombres simples: nada del registro puede escribir fuera del directorio.
fn safe_file_name(name: &str) -> Result<&str, String> {
    Path::new(name)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| *value == name && !name.starts_with('.'))
        .ok_or_else(|| format!("El nombre de archivo del modelo no es seguro: {name}"))
}

/// Contrato de entradas y salidas de una familia de modelos. Al cargar un
/// modelo, su sesión ONNX debe declarar exactamente estos nombres. Los demás
/// campos del registro (descripción, tipos, formas) sólo documentan.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FamilySpec {
    pub name: String,
    pub image: ImageSpec,
    #[serde(default)]
    pub parameters: Vec<ParameterSpec>,
    #[serde(default)]
    pub recurrent: Vec<RecurrentSpec>,
    pub alpha: AlphaSpec,
    #[serde(default)]
    pub ignored_outputs: Vec<String>,
}

/// Frame RGB planar normalizado que recibe el modelo.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageSpec {
    pub name: String,
    pub layout: String,
    pub channels: String,
    pub range: [f32; 2],
    /// Ancho y alto fijos; sin él, el motor elige el tamaño.
    #[serde(default)]
    pub fixed_size: Option<[usize; 2]>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParameterSpec {
    pub name: String,
}

/// Estado que una salida devuelve como entrada del frame siguiente.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RecurrentSpec {
    pub input: String,
    pub output: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AlphaSpec {
    pub name: String,
    pub range: [f32; 2],
}

impl FamilySpec {
    /// El pipeline entrega RGB planar NCHW en 0..1 y espera alfa en 0..1.
    pub fn check_supported(&self) -> Result<(), String> {
        let unit = |range: [f32; 2]| range == [0.0, 1.0];
        if self.image.layout != "NCHW"
            || self.image.channels != "RGB"
            || !unit(self.image.range)
            || !unit(self.alpha.range)
            || self
                .image
                .fixed_size
                .is_some_and(|[width, height]| width == 0 || height == 0)
        {
            return Err(format!(
                "Maski no admite la entrada o salida declarada para {}",
                self.name
            ));
        }
        Ok(())
    }

    fn expected_inputs(&self) -> Vec<&str> {
        let mut names: Vec<&str> = std::iter::once(self.image.name.as_str())
            .chain(
                self.parameters
                    .iter()
                    .map(|parameter| parameter.name.as_str()),
            )
            .chain(self.recurrent.iter().map(|state| state.input.as_str()))
            .collect();
        names.sort_unstable();
        names
    }

    fn expected_outputs(&self) -> Vec<&str> {
        let mut names: Vec<&str> = std::iter::once(self.alpha.name.as_str())
            .chain(self.recurrent.iter().map(|state| state.output.as_str()))
            .chain(self.ignored_outputs.iter().map(String::as_str))
            .collect();
        names.sort_unstable();
        names
    }

    /// Detecta un archivo de otra familia antes de ejecutar el primer frame.
    pub fn check_session<'a>(
        &self,
        inputs: impl IntoIterator<Item = &'a str>,
        outputs: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), String> {
        let mut inputs: Vec<&str> = inputs.into_iter().collect();
        let mut outputs: Vec<&str> = outputs.into_iter().collect();
        inputs.sort_unstable();
        outputs.sort_unstable();
        if inputs != self.expected_inputs() || outputs != self.expected_outputs() {
            return Err(format!(
                "El modelo no corresponde a {}: entradas {inputs:?} y salidas {outputs:?}, se esperaban {:?} y {:?}",
                self.name,
                self.expected_inputs(),
                self.expected_outputs()
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Deserialize)]
struct RegistryFile {
    families: std::collections::BTreeMap<String, FamilySpec>,
    models: Vec<ModelDescriptor>,
}

fn registry_file() -> Result<RegistryFile, String> {
    serde_json::from_str(REGISTRY)
        .map_err(|error| format!("El registro de modelos no es válido: {error}"))
}

pub fn family(name: &str) -> Result<FamilySpec, String> {
    registry_file()?
        .families
        .remove(name)
        .ok_or_else(|| format!("Familia de modelos desconocida: {name}"))
}

fn default_true() -> bool {
    true
}

fn development_models_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../models")
}

pub fn initialize(app: &AppHandle) -> Result<(), String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("No se pudo resolver el directorio de modelos: {error}"))?
        .join("models");
    fs::create_dir_all(&directory)
        .map_err(|error| format!("No se pudo crear el directorio de modelos: {error}"))?;
    let _ = MODELS_DIRECTORY.set(directory.clone());
    migrate_development_models(&directory)
}

pub fn models_directory() -> PathBuf {
    MODELS_DIRECTORY
        .get()
        .cloned()
        .unwrap_or_else(development_models_directory)
}

fn migrate_development_models(destination: &Path) -> Result<(), String> {
    let source = development_models_directory();
    if source == destination || !source.is_dir() {
        return Ok(());
    }
    let models = registry_file()?.models;
    for model in models.iter().filter(|model| model.installed_in(&source)) {
        for file in model.installed_files() {
            let destination_path = destination.join(file);
            if !destination_path.exists() {
                fs::copy(source.join(file), &destination_path).map_err(|error| {
                    format!(
                        "No se pudo migrar {} al directorio de Maski: {error}",
                        model.name
                    )
                })?;
            }
        }
    }
    let source_manifest = source.join("model.json");
    let destination_manifest = destination.join("model.json");
    if source_manifest.is_file() && !destination_manifest.exists() {
        fs::copy(source_manifest, destination_manifest)
            .map_err(|error| format!("No se pudo migrar el modelo activo: {error}"))?;
    }
    Ok(())
}

pub fn active_model_id() -> Option<String> {
    active_model_id_from_manifest()
}

pub fn registry() -> Result<Vec<ModelDescriptor>, String> {
    let RegistryFile {
        families,
        mut models,
    } = registry_file()?;
    let active_id = active_model_id_from_manifest();
    let cuda_available = maski_linux::cuda_available();
    for model in &mut models {
        model.available = model.installed_in(&models_directory());
        model.fixed_input = model.fixed_input.or_else(|| {
            families
                .get(&model.family)
                .and_then(|family| family.image.fixed_size)
        });
        model.active = active_id.as_deref() == Some(model.id.as_str());
        model.compatible = model.precision != "fp16" || cuda_available;
        model.unavailable_reason = (!model.compatible).then(|| {
            "FP16 requiere CUDA Toolkit, cuBLAS y cuDNN disponibles para ONNX Runtime".to_string()
        });
    }
    Ok(models)
}

fn active_model_id_from_manifest() -> Option<String> {
    let manifest = fs::read_to_string(models_directory().join("model.json"))
        .or_else(|_| fs::read_to_string(development_models_directory().join("model.json")))
        .ok()?;
    let value: serde_json::Value = serde_json::from_str(&manifest).ok()?;
    let models = registry_file().ok()?.models;
    // Un modelo retirado del registro deja de estar activo: la interfaz elige
    // otro disponible en lugar de fallar al iniciar.
    if let Some(id) = value
        .get("id")
        .or_else(|| value.get("modelId"))
        .and_then(|id| id.as_str())
    {
        return models
            .into_iter()
            .find(|model| model.id == id)
            .map(|model| model.id);
    }
    let file = value.get("file")?.as_str()?;
    models
        .into_iter()
        .find(|model| model.file == file)
        .map(|model| model.id)
}

/// Sin modelo elegido: el primero ya descargado o, si no hay, el primero del
/// registro. Su orden es el de preferencia, también para la ventana.
pub fn default_model_id() -> Result<String, String> {
    preferred(&registry()?)
        .map(|model| model.id.clone())
        .ok_or_else(|| "No hay un modelo compatible en el registro".into())
}

fn preferred(models: &[ModelDescriptor]) -> Option<&ModelDescriptor> {
    let compatible = || models.iter().filter(|model| model.compatible);
    compatible()
        .find(|model| model.available)
        .or_else(|| compatible().next())
}

pub fn descriptor(model_id: &str) -> Result<ModelDescriptor, String> {
    registry()?
        .into_iter()
        .find(|model| model.id == model_id)
        .ok_or_else(|| format!("Modelo desconocido: {model_id}"))
}

pub fn model_path(model_id: &str) -> Result<PathBuf, String> {
    let model = descriptor(model_id)?;
    for directory in [models_directory(), development_models_directory()] {
        if model.installed_in(&directory) {
            return Ok(directory.join(&model.file));
        }
    }
    Err(format!(
        "El modelo {} no está descargado. Puedes descargarlo desde Maski.",
        model.name
    ))
}

pub fn activate(model_id: &str) -> Result<ModelDescriptor, String> {
    let mut model = descriptor(model_id)?;
    let path = model_path(model_id)?;
    let active_link = models_directory().join("model.onnx");

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let temporary = models_directory().join("model.onnx.next");
        let _ = fs::remove_file(&temporary);
        symlink(&path, &temporary)
            .map_err(|error| format!("No se pudo preparar el modelo activo: {error}"))?;
        fs::rename(&temporary, &active_link)
            .map_err(|error| format!("No se pudo activar el modelo: {error}"))?;
    }

    let manifest = serde_json::to_vec_pretty(&model)
        .map_err(|error| format!("No se pudo serializar el modelo: {error}"))?;
    fs::write(models_directory().join("model.json"), manifest)
        .map_err(|error| format!("No se pudo guardar el modelo activo: {error}"))?;
    model.available = true;
    model.active = true;
    Ok(model)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub model_id: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub stage: &'static str,
}

pub fn download(
    model_id: &str,
    license_accepted: bool,
    mut progress: impl FnMut(DownloadProgress),
) -> Result<ModelDescriptor, String> {
    let mut model = descriptor(model_id)?;
    if !license_accepted {
        return Err(format!(
            "Debes aceptar la licencia {} del modelo antes de descargarlo",
            model.license
        ));
    }
    if !model.compatible {
        return Err(model
            .unavailable_reason
            .unwrap_or_else(|| "El modelo no es compatible con este equipo".into()));
    }
    let file_name = safe_file_name(&model.file)?;
    let download_name = if model.archive.is_some() {
        format!("{file_name}.zip")
    } else {
        file_name.to_string()
    };
    let directory = models_directory();
    fs::create_dir_all(&directory)
        .map_err(|error| format!("No se pudo crear el directorio de modelos: {error}"))?;
    let destination = directory.join(file_name);
    let temporary = directory.join(format!("{download_name}.part"));
    let report = |bytes, stage| DownloadProgress {
        model_id: model_id.into(),
        downloaded_bytes: bytes,
        total_bytes: model.size_bytes,
        stage,
    };
    progress(report(0, "downloading"));
    let result = (|| {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .timeout_global(Some(std::time::Duration::from_secs(600)))
            .timeout_connect(Some(std::time::Duration::from_secs(15)))
            .timeout_recv_body(Some(std::time::Duration::from_secs(30)))
            .build()
            .into();
        let mut response = agent
            .get(&model.download_url)
            .call()
            .map_err(|error| format!("No se pudo descargar el modelo: {error}"))?;
        let file = fs::File::create(&temporary)
            .map_err(|error| format!("No se pudo preparar la descarga: {error}"))?;
        let (bytes, hash) = stream_model(
            response.body_mut().as_reader(),
            file,
            model.size_bytes,
            |bytes| progress(report(bytes, "downloading")),
        )?;
        progress(report(bytes, "verifying"));
        validate_download(bytes, &hash, &model)?;
        if let Some(archive) = &model.archive {
            extract_archive(&temporary, &directory, archive)?;
            let _ = fs::remove_file(&temporary);
        } else {
            fs::rename(&temporary, &destination)
                .map_err(|error| format!("No se pudo guardar el modelo descargado: {error}"))?;
        }
        progress(report(bytes, "complete"));
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        progress(report(0, "error"));
        return Err(error);
    }
    model.available = true;
    Ok(model)
}

fn stream_model(
    mut reader: impl Read,
    mut writer: impl std::io::Write,
    expected_bytes: u64,
    mut progress: impl FnMut(u64),
) -> Result<(u64, String), String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    let mut received = 0;
    let mut last_report = std::time::Instant::now();
    loop {
        let count = match reader.read(&mut buffer) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result.map_err(|error| format!("La descarga se interrumpió: {error}"))?,
        };
        if count == 0 {
            break;
        }
        received += count as u64;
        if received > expected_bytes {
            return Err("La descarga supera el tamaño registrado del modelo".into());
        }
        writer
            .write_all(&buffer[..count])
            .map_err(|error| format!("No se pudo escribir el modelo: {error}"))?;
        hasher.update(&buffer[..count]);
        if last_report.elapsed() >= std::time::Duration::from_millis(100) {
            progress(received);
            last_report = std::time::Instant::now();
        }
    }
    writer
        .flush()
        .map_err(|error| format!("No se pudo guardar el modelo: {error}"))?;
    progress(received);
    Ok((received, format!("{:x}", hasher.finalize())))
}

/// Extrae sólo los archivos declarados, con los nombres del registro, y los
/// publica cuando todos coinciden en tamaño y SHA-256. Un fallo no deja
/// archivos parciales.
fn extract_archive(zip_path: &Path, directory: &Path, archive: &ArchiveSpec) -> Result<(), String> {
    let file = fs::File::open(zip_path)
        .map_err(|error| format!("No se pudo abrir el modelo descargado: {error}"))?;
    let mut zip = zip::ZipArchive::new(file)
        .map_err(|error| format!("El modelo descargado no es un ZIP válido: {error}"))?;
    let mut prepared = Vec::new();
    let result = (|| {
        for entry in &archive.files {
            let name = safe_file_name(&entry.file)?;
            let mut source = zip
                .by_name(&entry.path)
                .map_err(|_| format!("El ZIP del modelo no contiene {}", entry.path))?;
            if source.size() != entry.size_bytes {
                return Err(format!("El tamaño de {name} dentro del ZIP no coincide"));
            }
            let temporary = directory.join(format!("{name}.part"));
            prepared.push(temporary.clone());
            let output = fs::File::create(&temporary)
                .map_err(|error| format!("No se pudo extraer {name}: {error}"))?;
            let (bytes, hash) = stream_model(&mut source, output, entry.size_bytes, |_| {})?;
            if bytes != entry.size_bytes || hash != entry.sha256 {
                return Err(format!("La verificación SHA-256 de {name} falló"));
            }
        }
        for (entry, temporary) in archive.files.iter().zip(&prepared) {
            fs::rename(temporary, directory.join(&entry.file))
                .map_err(|error| format!("No se pudo instalar {}: {error}", entry.file))?;
        }
        Ok(())
    })();
    if result.is_err() {
        for temporary in &prepared {
            let _ = fs::remove_file(temporary);
        }
    }
    result
}

fn validate_download(bytes: u64, hash: &str, model: &ModelDescriptor) -> Result<(), String> {
    if bytes != model.size_bytes {
        return Err(format!(
            "El tamaño del modelo no coincide: {bytes} bytes recibidos, {} esperados",
            model.size_bytes
        ));
    }
    if hash != model.sha256 {
        return Err("La verificación SHA-256 del modelo falló".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_model_has_a_supported_family() {
        let registry = registry_file().unwrap();
        for family in registry.families.values() {
            family.check_supported().unwrap();
        }
        for model in &registry.models {
            assert!(
                registry.families.contains_key(&model.family),
                "{}",
                model.id
            );
        }
    }

    #[test]
    fn archive_models_install_their_onnx_with_safe_names() {
        for model in registry_file().unwrap().models {
            safe_file_name(&model.file).unwrap();
            let files = model.installed_files();
            assert!(files.contains(&model.file.as_str()), "{}", model.id);
            for file in files {
                safe_file_name(file).unwrap();
            }
        }
        assert!(safe_file_name("../modelo.onnx").is_err());
        assert!(safe_file_name(".oculto").is_err());
    }

    struct TempDirectory(PathBuf);
    impl TempDirectory {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("maski-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(fs::File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }

    fn archive_file(path: &str, file: &str, data: &[u8]) -> ArchiveFile {
        ArchiveFile {
            path: path.into(),
            file: file.into(),
            size_bytes: data.len() as u64,
            sha256: format!("{:x}", Sha256::digest(data)),
        }
    }

    fn installed(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name != "modelo.zip")
            .collect();
        names.sort();
        names
    }

    #[test]
    fn extracts_only_declared_files_after_verifying_each_hash() {
        let directory = TempDirectory::new("archive-ok");
        let zip_path = directory.0.join("modelo.zip");
        write_zip(
            &zip_path,
            &[
                ("pkg/metadata.json", b"{}"),
                ("pkg/modelo.onnx", b"grafo onnx"),
                ("pkg/modelo.data", &[7; 70_000]),
                ("../fuera.onnx", b"no"),
            ],
        );
        let archive = ArchiveSpec {
            files: vec![
                archive_file("pkg/modelo.onnx", "modelo.onnx", b"grafo onnx"),
                archive_file("pkg/modelo.data", "modelo.data", &[7; 70_000]),
            ],
        };
        extract_archive(&zip_path, &directory.0, &archive).unwrap();
        assert_eq!(installed(&directory.0), ["modelo.data", "modelo.onnx"]);
        assert_eq!(
            fs::read(directory.0.join("modelo.onnx")).unwrap(),
            b"grafo onnx"
        );
        assert_eq!(
            fs::read(directory.0.join("modelo.data")).unwrap(),
            [7; 70_000]
        );
    }

    #[test]
    fn failed_archive_extraction_leaves_no_partial_model() {
        let directory = TempDirectory::new("archive-error");
        let zip_path = directory.0.join("modelo.zip");
        write_zip(
            &zip_path,
            &[
                ("pkg/modelo.onnx", b"grafo onnx"),
                ("pkg/modelo.data", b"pesos"),
            ],
        );
        let onnx = archive_file("pkg/modelo.onnx", "modelo.onnx", b"grafo onnx");
        let mut wrong_hash = archive_file("pkg/modelo.data", "modelo.data", b"pesos");
        wrong_hash.sha256 = "0".repeat(64);
        let mut wrong_size = archive_file("pkg/modelo.data", "modelo.data", b"pesos");
        wrong_size.size_bytes += 1;
        let cases = [
            wrong_hash,
            wrong_size,
            archive_file("pkg/falta.data", "modelo.data", b"pesos"),
            archive_file("pkg/modelo.data", "../modelo.data", b"pesos"),
        ];
        for second in cases {
            let archive = ArchiveSpec {
                files: vec![onnx.clone(), second],
            };
            assert!(extract_archive(&zip_path, &directory.0, &archive).is_err());
            assert!(
                installed(&directory.0).is_empty(),
                "{:?}",
                installed(&directory.0)
            );
        }
        fs::write(&zip_path, b"no es un zip").unwrap();
        let archive = ArchiveSpec { files: vec![onnx] };
        assert!(extract_archive(&zip_path, &directory.0, &archive).is_err());
    }

    #[test]
    fn prefers_longpipe_large_but_keeps_an_installed_model() {
        let mut models = registry_file().unwrap().models;
        assert_eq!(preferred(&models).unwrap().id, "longpipe-large-fp32");
        // Quien ya tenía RVM no se queda sin efectos por el cambio.
        let rvm = models
            .iter_mut()
            .find(|model| model.id == "rvm-mobilenetv3-fp32")
            .unwrap();
        rvm.available = true;
        assert_eq!(preferred(&models).unwrap().id, "rvm-mobilenetv3-fp32");
    }

    #[test]
    fn rejects_sessions_from_another_family() {
        let rvm = family("rvm").unwrap();
        let inputs = ["src", "r1i", "r2i", "r3i", "r4i", "downsample_ratio"];
        let outputs = ["fgr", "pha", "r1o", "r2o", "r3o", "r4o"];
        rvm.check_session(inputs, outputs).unwrap();
        assert!(rvm.check_session(["image"], ["mask"]).is_err());
        assert!(rvm.check_session(inputs, ["pha"]).is_err());
        assert!(family("desconocida").is_err());
    }
    #[test]
    fn streams_with_bounded_bytes_progress_and_incremental_hash() {
        let bytes = vec![42; 128 * 1024 + 7];
        let mut destination = Vec::new();
        let mut progress = Vec::new();
        let (received, hash) =
            stream_model(&bytes[..], &mut destination, bytes.len() as u64, |count| {
                progress.push(count)
            })
            .unwrap();
        assert_eq!(destination, bytes);
        assert_eq!(received, bytes.len() as u64);
        assert_eq!(hash, format!("{:x}", Sha256::digest(&bytes)));
        assert_eq!(progress.last(), Some(&received));
        assert!(progress.windows(2).all(|pair| pair[0] <= pair[1]));
        let mut model = registry_file().unwrap().models.remove(0);
        model.size_bytes = received;
        model.sha256 = hash.clone();
        assert!(validate_download(received, &hash, &model).is_ok());
        assert!(
            validate_download(received - 1, &hash, &model)
                .unwrap_err()
                .contains("tamaño")
        );
        assert!(
            validate_download(received, "wrong", &model)
                .unwrap_err()
                .contains("SHA-256")
        );
        destination.clear();
        assert!(stream_model(&bytes[..], &mut destination, 100, |_| {}).is_err());
        assert!(destination.is_empty());
    }

    #[test]
    fn rejects_a_failed_read_without_reporting_completion() {
        struct Fails;
        impl Read for Fails {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("sin red"))
            }
        }
        let mut progress = Vec::new();
        assert!(
            stream_model(Fails, Vec::new(), 100, |bytes| progress.push(bytes))
                .unwrap_err()
                .contains("sin red")
        );
        assert!(progress.is_empty());
        // Sin aceptar la licencia no se abre ninguna conexión.
        for (id, license) in [
            ("rvm-mobilenetv3-fp32", "GPL-3.0"),
            ("mediapipe-selfie-fp32", "Apache-2.0"),
        ] {
            assert!(
                download(id, false, |_| {})
                    .unwrap_err()
                    .contains(&format!("licencia {license}"))
            );
        }
        assert!(download("unknown", true, |_| {}).is_err());
    }
}
