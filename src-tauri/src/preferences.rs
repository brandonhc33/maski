use crate::types::SourceKind;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

const PREFERENCES_VERSION: u32 = 7;

fn default_tone() -> u8 {
    100
}

fn default_temporal_smoothing() -> u8 {
    65
}

/// Calidad del recorte por perfil; RVM la traduce a su entrada (`Auto` usa el
/// refinador sólo con CUDA y capturas de al menos 640×360).
pub use maski_core::SegmentationQuality;

/// Uso del control `brightness` de la webcam. Los perfiles anteriores no lo
/// tocan: la cámara conserva su valor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CameraBrightnessMode {
    #[default]
    Camera,
    Manual,
    Auto,
}

/// Variante del fondo de video elegida por perfil.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoResolution {
    #[default]
    #[serde(rename = "auto")]
    Auto,
    #[serde(rename = "720")]
    Hd,
    #[serde(rename = "1080")]
    FullHd,
    #[serde(rename = "original")]
    Original,
}

impl VideoResolution {
    pub(crate) fn preferred_height(self) -> Option<u32> {
        match self {
            Self::Auto => None,
            Self::Hd => Some(720),
            Self::FullHd => Some(1080),
            Self::Original => Some(u32::MAX),
        }
    }
}

pub(crate) fn default_standby_video_resolution() -> VideoResolution {
    VideoResolution::Original
}

fn default_camera_brightness() -> u8 {
    50
}

/// Ids de veadotube: los mismos límites que acepta su cliente.
const MAX_EXPRESSION_TEXT: usize = 256;

/// Expresión preferida de veadotube: el estado `expression` del nodo
/// `stateEvents` `group` (en mini, el nodo `mini`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreferredExpression {
    pub group: String,
    pub expression: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraProfile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub camera_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub model_id: String,
    pub mode: String,
    pub color: String,
    pub blur_strength: u8,
    pub detection_sensitivity: u8,
    pub edge_softness: u8,
    #[serde(default = "default_temporal_smoothing")]
    pub temporal_smoothing: u8,
    #[serde(default = "default_tone")]
    pub brightness: u8,
    #[serde(default = "default_tone")]
    pub contrast: u8,
    pub background_id: Option<String>,
    #[serde(default)]
    pub standby_background_id: Option<String>,
    #[serde(default)]
    pub video_resolution: VideoResolution,
    #[serde(default = "default_standby_video_resolution")]
    pub standby_video_resolution: VideoResolution,
    #[serde(default)]
    pub mirror_composition: bool,
    #[serde(default)]
    pub mirror_camera: bool,
    #[serde(default)]
    pub mirror_background: bool,
    #[serde(default)]
    pub mirror_standby_background: bool,
    #[serde(default)]
    pub prioritize_frame_rate: bool,
    #[serde(default)]
    pub segmentation_quality: SegmentationQuality,
    #[serde(default)]
    pub camera_brightness_mode: CameraBrightnessMode,
    /// Porcentaje del rango de la cámara para el modo manual.
    #[serde(default = "default_camera_brightness")]
    pub camera_brightness: u8,
    /// Los perfiles anteriores usan la cámara.
    #[serde(default)]
    pub source: SourceKind,
    /// La última elegida en Maski; al aplicar el perfil se pone si existe en
    /// el avatar.
    #[serde(default)]
    pub expression: Option<PreferredExpression>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreferencesStore {
    #[serde(default = "preferences_version")]
    pub version: u32,
    #[serde(default)]
    pub profiles: Vec<CameraProfile>,
    #[serde(default)]
    pub active_profile_ids: HashMap<String, String>,
    #[serde(default)]
    pub last_profile_id: Option<String>,
}

fn preferences_version() -> u32 {
    PREFERENCES_VERSION
}

impl Default for PreferencesStore {
    fn default() -> Self {
        Self {
            version: PREFERENCES_VERSION,
            profiles: Vec::new(),
            active_profile_ids: HashMap::new(),
            last_profile_id: None,
        }
    }
}

fn preferences_path(app: &AppHandle) -> Result<PathBuf, String> {
    let directory = app
        .path()
        .app_config_dir()
        .map_err(|error| format!("No se pudo resolver la configuración de Maski: {error}"))?;
    fs::create_dir_all(&directory)
        .map_err(|error| format!("No se pudo crear la carpeta de configuración: {error}"))?;
    Ok(directory.join("profiles.json"))
}

pub fn load(app: &AppHandle) -> Result<PreferencesStore, String> {
    let path = preferences_path(app)?;
    if !path.exists() {
        return Ok(PreferencesStore::default());
    }
    let contents = fs::read_to_string(&path)
        .map_err(|error| format!("No se pudieron leer los perfiles: {error}"))?;
    let mut store: PreferencesStore = serde_json::from_str(&contents)
        .map_err(|error| format!("La configuración guardada no es válida: {error}"))?;
    store.version = PREFERENCES_VERSION;
    Ok(store)
}

fn write(app: &AppHandle, store: &PreferencesStore) -> Result<(), String> {
    let path = preferences_path(app)?;
    let json = serde_json::to_string_pretty(store)
        .map_err(|error| format!("No se pudieron serializar los perfiles: {error}"))?;
    fs::write(path, json).map_err(|error| format!("No se pudieron guardar los perfiles: {error}"))
}

fn validate(profile: &CameraProfile) -> Result<(), String> {
    if profile.name.trim().is_empty() || profile.name.chars().count() > 80 {
        return Err("El nombre del perfil debe tener entre 1 y 80 caracteres".into());
    }
    if profile.camera_path.trim().is_empty() {
        return Err("El perfil debe pertenecer a un dispositivo de entrada".into());
    }
    if profile.width == 0 || profile.height == 0 || profile.width > 3840 || profile.height > 2160 {
        return Err(format!(
            "Resolución inválida: {}x{}",
            profile.width, profile.height
        ));
    }
    if !(1..=120).contains(&profile.fps) {
        return Err("Los FPS deben estar entre 1 y 120".into());
    }
    if !matches!(
        profile.mode.as_str(),
        "transparent" | "blur" | "color" | "image"
    ) {
        return Err("El efecto guardado no es válido".into());
    }
    if profile.model_id.trim().is_empty() {
        return Err("El perfil debe incluir un modelo".into());
    }
    if !(50..=150).contains(&profile.brightness) || !(50..=150).contains(&profile.contrast) {
        return Err("El brillo y el contraste deben estar entre 50% y 150%".into());
    }
    if profile.expression.as_ref().is_some_and(|preferred| {
        [&preferred.group, &preferred.expression]
            .iter()
            .any(|text| text.is_empty() || text.len() > MAX_EXPRESSION_TEXT)
    }) {
        return Err("La expresión guardada de veadotube no es válida".into());
    }
    Ok(())
}

pub fn save(app: &AppHandle, mut profile: CameraProfile) -> Result<PreferencesStore, String> {
    profile.name = profile.name.trim().to_string();
    validate(&profile)?;
    let mut store = load(app)?;
    if profile.id.trim().is_empty() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("No se pudo crear el perfil: {error}"))?
            .as_millis();
        profile.id = format!("profile-{timestamp}");
    }

    if let Some(existing) = store.profiles.iter_mut().find(|item| item.id == profile.id) {
        *existing = profile.clone();
    } else {
        store.profiles.push(profile.clone());
    }
    store
        .active_profile_ids
        .insert(profile.camera_path.clone(), profile.id.clone());
    store.last_profile_id = Some(profile.id);
    write(app, &store)?;
    Ok(store)
}

pub fn delete(app: &AppHandle, profile_id: &str) -> Result<PreferencesStore, String> {
    let mut store = load(app)?;
    let removed = store
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .cloned()
        .ok_or_else(|| "El perfil ya no existe".to_string())?;
    store.profiles.retain(|profile| profile.id != profile_id);
    if store.last_profile_id.as_deref() == Some(profile_id) {
        store.last_profile_id = None;
    }
    if store
        .active_profile_ids
        .get(&removed.camera_path)
        .is_some_and(|id| id == profile_id)
    {
        if let Some(fallback) = store
            .profiles
            .iter()
            .find(|profile| profile.camera_path == removed.camera_path)
        {
            store
                .active_profile_ids
                .insert(removed.camera_path, fallback.id.clone());
        } else {
            store.active_profile_ids.remove(&removed.camera_path);
        }
    }
    write(app, &store)?;
    Ok(store)
}

impl PreferencesStore {
    /// El perfil que usa la bandeja: el último guardado o, si no, el primero.
    fn last_active_mut(&mut self) -> Option<&mut CameraProfile> {
        let index = self
            .last_profile_id
            .as_deref()
            .and_then(|id| self.profiles.iter().position(|profile| profile.id == id))
            .unwrap_or(0);
        self.profiles.get_mut(index)
    }
}

pub fn last_active(app: &AppHandle) -> Result<CameraProfile, String> {
    load(app)?
        .last_active_mut()
        .map(|profile| profile.clone())
        .ok_or_else(|| {
            "Abre Maski y guarda al menos un perfil antes de activarlo desde el tray".to_string()
        })
}

/// La fuente elegida en la bandeja se guarda en su perfil, como el
/// autoguardado de la ventana.
pub fn save_last_active_source(app: &AppHandle, source: SourceKind) -> Result<(), String> {
    let mut store = load(app)?;
    match store.last_active_mut() {
        Some(profile) if profile.source != source => profile.source = source,
        _ => return Ok(()),
    }
    write(app, &store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_store_is_versioned_and_empty() {
        let store = PreferencesStore::default();
        assert_eq!(store.version, PREFERENCES_VERSION);
        assert!(store.profiles.is_empty());
        assert!(store.active_profile_ids.is_empty());
    }

    fn profile(id: &str) -> CameraProfile {
        CameraProfile {
            id: id.into(),
            name: "Reunión".into(),
            camera_path: "/dev/video0".into(),
            width: 1280,
            height: 720,
            fps: 30,
            model_id: "model".into(),
            mode: "blur".into(),
            color: "#000000".into(),
            blur_strength: 40,
            detection_sensitivity: 60,
            edge_softness: 40,
            temporal_smoothing: 65,
            brightness: 100,
            contrast: 100,
            background_id: None,
            standby_background_id: None,
            video_resolution: VideoResolution::Auto,
            standby_video_resolution: VideoResolution::Original,
            mirror_composition: false,
            mirror_camera: false,
            mirror_background: false,
            mirror_standby_background: false,
            prioritize_frame_rate: false,
            segmentation_quality: SegmentationQuality::Auto,
            camera_brightness_mode: CameraBrightnessMode::Camera,
            camera_brightness: 50,
            source: SourceKind::Camera,
            expression: None,
        }
    }

    #[test]
    fn rejects_invalid_capture_formats() {
        let mut profile = profile("");
        assert!(validate(&profile).is_ok());
        profile.width = 0;
        assert!(validate(&profile).is_err());
    }

    #[test]
    fn rejects_empty_or_oversized_expressions() {
        let mut profile = profile("");
        for (group, expression, valid) in [
            ("mini", "aaAAA!", true),
            ("", "aaAAA!", false),
            ("mini", "", false),
            ("mini", &"x".repeat(MAX_EXPRESSION_TEXT + 1), false),
        ] {
            profile.expression = Some(PreferredExpression {
                group: group.into(),
                expression: expression.into(),
            });
            assert_eq!(
                validate(&profile).is_ok(),
                valid,
                "{group:?} {expression:?}"
            );
        }
    }

    #[test]
    fn old_profiles_receive_the_default_temporal_smoothing() {
        let mut profile: CameraProfile = serde_json::from_value(serde_json::json!({
            "id": "profile-1",
            "name": "Perfil anterior",
            "cameraPath": "/dev/video0",
            "width": 1280,
            "height": 720,
            "fps": 30,
            "modelId": "model",
            "mode": "blur",
            "color": "#000000",
            "blurStrength": 40,
            "detectionSensitivity": 60,
            "edgeSoftness": 40,
            "brightness": 100,
            "contrast": 100,
            "backgroundId": null
        }))
        .unwrap();

        assert_eq!(profile.temporal_smoothing, 65);
        assert_eq!(profile.standby_background_id, None);
        assert_eq!(profile.video_resolution, VideoResolution::Auto);
        assert_eq!(profile.standby_video_resolution, VideoResolution::Original);
        assert!(!profile.mirror_composition);
        assert!(!profile.mirror_camera);
        assert!(!profile.mirror_standby_background);
        assert_eq!(profile.segmentation_quality, SegmentationQuality::Auto);
        assert_eq!(profile.camera_brightness_mode, CameraBrightnessMode::Camera);
        assert_eq!(profile.camera_brightness, 50);
        assert_eq!(profile.source, SourceKind::Camera);
        assert_eq!(profile.expression, None);

        profile.mirror_standby_background = true;
        profile.mirror_composition = true;
        profile.mirror_camera = true;
        let saved = serde_json::to_value(&profile).unwrap();
        assert_eq!(saved["mirrorStandbyBackground"], true);
        assert_eq!(saved["mirrorComposition"], true);
        assert_eq!(saved["mirrorCamera"], true);
        let restored: CameraProfile = serde_json::from_value(saved).unwrap();
        assert!(restored.mirror_standby_background);
        assert!(restored.mirror_composition);
        assert!(restored.mirror_camera);
        assert!(!restored.mirror_background);
    }

    #[test]
    fn profiles_keep_their_source_and_preferred_expression() {
        let mut profile = profile("profile-1");
        profile.source = SourceKind::Veadotube;
        profile.expression = Some(PreferredExpression {
            group: "mini".into(),
            expression: "aaAAA! 2".into(),
        });
        let saved = serde_json::to_value(&profile).unwrap();
        assert_eq!(saved["source"], "veadotube");
        assert_eq!(
            saved["expression"],
            serde_json::json!({ "group": "mini", "expression": "aaAAA! 2" })
        );
        let restored: CameraProfile = serde_json::from_value(saved).unwrap();
        assert_eq!(restored.source, SourceKind::Veadotube);
        assert_eq!(restored.expression, profile.expression);
        // Una fuente desconocida no se confunde con la cámara.
        let mut unknown = serde_json::to_value(&profile).unwrap();
        unknown["source"] = "ventana".into();
        assert!(serde_json::from_value::<CameraProfile>(unknown).is_err());
    }

    #[test]
    fn the_tray_uses_and_updates_the_last_saved_profile() {
        let mut store = PreferencesStore {
            profiles: vec![profile("profile-1"), profile("profile-2")],
            last_profile_id: Some("profile-2".into()),
            ..PreferencesStore::default()
        };
        store.last_active_mut().unwrap().source = SourceKind::Veadotube;
        assert_eq!(store.profiles[0].source, SourceKind::Camera);
        assert_eq!(store.profiles[1].source, SourceKind::Veadotube);
        // Sin último perfil (o si se borró), el primero.
        for last in [None, Some("borrado".to_string())] {
            store.last_profile_id = last;
            assert_eq!(store.last_active_mut().unwrap().id, "profile-1");
        }
        assert!(PreferencesStore::default().last_active_mut().is_none());
    }

    #[test]
    fn old_camera_mirror_keeps_its_behavior_without_enabling_composition_mirror() {
        let profile: CameraProfile = serde_json::from_value(serde_json::json!({
            "name": "Perfil con espejo",
            "cameraPath": "/dev/video0",
            "width": 1280,
            "height": 720,
            "fps": 30,
            "modelId": "model",
            "mode": "image",
            "color": "#000000",
            "blurStrength": 40,
            "detectionSensitivity": 60,
            "edgeSoftness": 40,
            "backgroundId": "background",
            "mirrorCamera": true,
            "mirrorBackground": true
        }))
        .unwrap();

        assert!(profile.mirror_camera);
        assert!(profile.mirror_background);
        assert!(!profile.mirror_composition);
    }

    #[test]
    fn video_resolution_round_trips_and_selects_the_requested_variant() {
        for (value, name, height) in [
            (VideoResolution::Auto, "auto", None),
            (VideoResolution::Hd, "720", Some(720)),
            (VideoResolution::FullHd, "1080", Some(1080)),
            (VideoResolution::Original, "original", Some(u32::MAX)),
        ] {
            let json = serde_json::to_value(value).unwrap();
            assert_eq!(json, name);
            assert_eq!(
                serde_json::from_value::<VideoResolution>(json).unwrap(),
                value
            );
            assert_eq!(value.preferred_height(), height);
        }
    }

    #[test]
    fn segmentation_quality_round_trips_with_lowercase_names() {
        for (quality, name) in [
            (SegmentationQuality::Auto, "auto"),
            (SegmentationQuality::Performance, "performance"),
            (SegmentationQuality::Detail, "detail"),
        ] {
            assert_eq!(serde_json::to_value(quality).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<SegmentationQuality>(name.into()).unwrap(),
                quality
            );
        }
        assert!(serde_json::from_value::<SegmentationQuality>("ultra".into()).is_err());
        for (mode, name) in [
            (CameraBrightnessMode::Camera, "camera"),
            (CameraBrightnessMode::Manual, "manual"),
            (CameraBrightnessMode::Auto, "auto"),
        ] {
            assert_eq!(serde_json::to_value(mode).unwrap(), name);
            assert_eq!(
                serde_json::from_value::<CameraBrightnessMode>(name.into()).unwrap(),
                mode
            );
        }
    }
}
