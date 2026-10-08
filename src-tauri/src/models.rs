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
    for model in models {
        let source_path = source.join(&model.file);
        let destination_path = destination.join(&model.file);
        if source_path.is_file() && !destination_path.exists() {
            fs::copy(&source_path, &destination_path).map_err(|error| {
                format!(
                    "No se pudo migrar {} al directorio de Maski: {error}",
                    model.name
                )
            })?;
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
    let mut models = registry_file()?.models;
    let active_id = active_model_id_from_manifest();
    let cuda_available = maski_linux::cuda_available();
    for model in &mut models {
        model.available = models_directory().join(&model.file).is_file();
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

pub fn descriptor(model_id: &str) -> Result<ModelDescriptor, String> {
    registry()?
        .into_iter()
        .find(|model| model.id == model_id)
        .ok_or_else(|| format!("Modelo desconocido: {model_id}"))
}

pub fn model_path(model_id: &str) -> Result<PathBuf, String> {
    let model = descriptor(model_id)?;
    let path = models_directory().join(&model.file);
    if path.is_file() {
        return Ok(path);
    }
    let development_path = development_models_directory().join(&model.file);
    if development_path.is_file() {
        return Ok(development_path);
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
    if !license_accepted {
        return Err("Debes aceptar la licencia GPL-3.0 del modelo antes de descargarlo".into());
    }
    let mut model = descriptor(model_id)?;
    if !model.compatible {
        return Err(model
            .unavailable_reason
            .unwrap_or_else(|| "El modelo no es compatible con este equipo".into()));
    }
    let file_name = Path::new(&model.file)
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| *value == model.file)
        .ok_or("El nombre de archivo del modelo no es seguro")?;
    let directory = models_directory();
    fs::create_dir_all(&directory)
        .map_err(|error| format!("No se pudo crear el directorio de modelos: {error}"))?;
    let destination = directory.join(file_name);
    let temporary = directory.join(format!("{file_name}.part"));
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
        fs::rename(&temporary, &destination)
            .map_err(|error| format!("No se pudo guardar el modelo descargado: {error}"))?;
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
        assert!(
            download("unknown", false, |_| {})
                .unwrap_err()
                .contains("licencia")
        );
    }
}
