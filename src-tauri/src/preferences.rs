use crate::types::SourceKind;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
use tauri::{AppHandle, Manager};

const PREFERENCES_VERSION: u32 = 8;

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
    /// Ids de las apps que activan este perfil al abrir la cámara.
    #[serde(default)]
    pub apps: Vec<String>,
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
    /// Con el que Maski empieza siempre; sin él, con el último usado.
    #[serde(default)]
    pub startup_profile_id: Option<String>,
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
            startup_profile_id: None,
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

/// La ventana guarda en el hilo principal y la bandeja en otro: cada lectura
/// y cada cambio completo de `profiles.json` se hacen sin que otro se cuele.
static STORE: Mutex<()> = Mutex::new(());

fn lock_store() -> Result<MutexGuard<'static, ()>, String> {
    STORE
        .lock()
        .map_err(|_| "No se pudo acceder a los perfiles".to_string())
}

pub fn load(app: &AppHandle) -> Result<PreferencesStore, String> {
    let path = preferences_path(app)?;
    let _store = lock_store()?;
    read(&path)
}

fn read(path: &Path) -> Result<PreferencesStore, String> {
    if !path.exists() {
        return Ok(PreferencesStore::default());
    }
    let contents = fs::read_to_string(path)
        .map_err(|error| format!("No se pudieron leer los perfiles: {error}"))?;
    let mut store: PreferencesStore = serde_json::from_str(&contents)
        .map_err(|error| format!("La configuración guardada no es válida: {error}"))?;
    store.version = PREFERENCES_VERSION;
    Ok(store)
}

fn write(path: &Path, store: &PreferencesStore) -> Result<(), String> {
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
    if profile.apps.len() > 32
        || profile
            .apps
            .iter()
            .any(|app| app.trim().is_empty() || app.len() > 80)
    {
        return Err("La lista de apps del perfil no es válida".into());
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

/// `startup` marca o desmarca el perfil de inicio; `None` (el autoguardado) no
/// lo toca.
pub fn save(
    app: &AppHandle,
    mut profile: CameraProfile,
    startup: Option<bool>,
) -> Result<PreferencesStore, String> {
    profile.name = profile.name.trim().to_string();
    validate(&profile)?;
    let path = preferences_path(app)?;
    let _store = lock_store()?;
    let mut store = read(&path)?;
    if profile.id.trim().is_empty() {
        let timestamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("No se pudo crear el perfil: {error}"))?
            .as_millis();
        profile.id = format!("profile-{timestamp}");
    }

    store.claim_apps(&profile);
    if let Some(existing) = store.profiles.iter_mut().find(|item| item.id == profile.id) {
        *existing = profile.clone();
    } else {
        store.profiles.push(profile.clone());
    }
    store
        .active_profile_ids
        .insert(profile.camera_path.clone(), profile.id.clone());
    if let Some(startup) = startup {
        store.set_startup(&profile.id, startup);
    }
    store.last_profile_id = Some(profile.id);
    write(&path, &store)?;
    Ok(store)
}

pub fn delete(app: &AppHandle, profile_id: &str) -> Result<PreferencesStore, String> {
    let path = preferences_path(app)?;
    let _store = lock_store()?;
    let mut store = read(&path)?;
    let removed = store
        .profiles
        .iter()
        .find(|profile| profile.id == profile_id)
        .cloned()
        .ok_or_else(|| "El perfil ya no existe".to_string())?;
    store.check_removable(&removed)?;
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
    write(&path, &store)?;
    Ok(store)
}

/// El orden de la lista es el de la ventana, el modo mini y la bandeja.
pub fn reorder(app: &AppHandle, ids: &[String]) -> Result<PreferencesStore, String> {
    let path = preferences_path(app)?;
    let _store = lock_store()?;
    let mut store = read(&path)?;
    store.reorder(ids)?;
    write(&path, &store)?;
    Ok(store)
}

/// Submenú «Perfil» de la bandeja: id y nombre de cada perfil, en el orden
/// del selector de la ventana, y el activo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayProfiles {
    pub entries: Vec<(String, String)>,
    pub active: Option<String>,
}

impl PreferencesStore {
    /// El perfil que usa la bandeja: el último guardado o, si no, el primero.
    fn last_active_index(&self) -> Option<usize> {
        let index = self
            .last_profile_id
            .as_deref()
            .and_then(|id| self.profiles.iter().position(|profile| profile.id == id))
            .unwrap_or(0);
        (index < self.profiles.len()).then_some(index)
    }

    /// Sólo hay uno: marcar otro sustituye al anterior.
    fn set_startup(&mut self, profile_id: &str, startup: bool) {
        if startup {
            self.startup_profile_id = Some(profile_id.into());
        } else if self.startup_profile_id.as_deref() == Some(profile_id) {
            self.startup_profile_id = None;
        }
    }

    /// Reparte `ids` entre los puestos que ya ocupan: los perfiles de otras
    /// webcams, que la ventana no muestra, no se mueven.
    fn reorder(&mut self, ids: &[String]) -> Result<(), String> {
        let slots: Vec<usize> = (0..self.profiles.len())
            .filter(|&index| ids.contains(&self.profiles[index].id))
            .collect();
        let ordered: Vec<CameraProfile> = ids
            .iter()
            .filter_map(|id| self.profiles.iter().find(|profile| profile.id == *id))
            .cloned()
            .collect();
        if slots.len() != ids.len() || ordered.len() != ids.len() {
            return Err("La lista de perfiles cambió. Vuelve a ordenarla.".into());
        }
        for (slot, profile) in slots.into_iter().zip(ordered) {
            self.profiles[slot] = profile;
        }
        Ok(())
    }

    fn check_removable(&self, profile: &CameraProfile) -> Result<(), String> {
        if self.startup_profile_id.as_deref() == Some(profile.id.as_str()) {
            return Err(format!(
                "Maski se abre con «{}». Marca otro perfil de inicio antes de eliminarlo.",
                profile.name
            ));
        }
        Ok(())
    }

    /// Una app activa un solo perfil por webcam: el último que la pidió.
    fn claim_apps(&mut self, profile: &CameraProfile) {
        for other in &mut self.profiles {
            if other.id != profile.id && other.camera_path == profile.camera_path {
                other.apps.retain(|app| !profile.apps.contains(app));
            }
        }
    }

    /// El perfil que pide una app, si no es ya el activo. Sólo entre los de la
    /// webcam en uso: cambiar de webcam no se hace sin pedirlo.
    pub fn profile_for_app(&self, app: &str) -> Option<&CameraProfile> {
        let active = &self.profiles[self.last_active_index()?];
        self.profiles
            .iter()
            .find(|profile| {
                profile.camera_path == active.camera_path && profile.apps.iter().any(|id| id == app)
            })
            .filter(|profile| profile.id != active.id)
    }

    fn last_active_mut(&mut self) -> Option<&mut CameraProfile> {
        self.last_active_index()
            .map(|index| &mut self.profiles[index])
    }

    /// Los perfiles de la cámara del activo, como el selector de la ventana.
    pub fn tray_profiles(&self) -> TrayProfiles {
        let Some(active) = self.last_active_index().map(|index| &self.profiles[index]) else {
            return TrayProfiles::default();
        };
        TrayProfiles {
            entries: self
                .profiles
                .iter()
                .filter(|profile| profile.camera_path == active.camera_path)
                .map(|profile| (profile.id.clone(), profile.name.clone()))
                .collect(),
            active: Some(active.id.clone()),
        }
    }

    /// Lo deja activo como el selector de la ventana, sin cambiar el perfil.
    fn select(&mut self, profile_id: &str) -> Result<CameraProfile, String> {
        let profile = self
            .profiles
            .iter()
            .find(|profile| profile.id == profile_id)
            .cloned()
            .ok_or_else(|| "El perfil ya no existe".to_string())?;
        self.active_profile_ids
            .insert(profile.camera_path.clone(), profile.id.clone());
        self.last_profile_id = Some(profile.id.clone());
        Ok(profile)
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
    let path = preferences_path(app)?;
    let _store = lock_store()?;
    let mut store = read(&path)?;
    match store.last_active_mut() {
        Some(profile) if profile.source != source => profile.source = source,
        _ => return Ok(()),
    }
    write(&path, &store)
}

/// El perfil elegido en la bandeja queda activo (`lastProfileId` y
/// `activeProfileIds`) sin reescribirlo.
pub fn select(
    app: &AppHandle,
    profile_id: &str,
) -> Result<(PreferencesStore, CameraProfile), String> {
    select_at(&preferences_path(app)?, profile_id)
}

fn select_at(path: &Path, profile_id: &str) -> Result<(PreferencesStore, CameraProfile), String> {
    let _store = lock_store()?;
    let mut store = read(path)?;
    let profile = store.select(profile_id)?;
    write(path, &store)?;
    Ok((store, profile))
}

/// Al abrir Maski: el perfil de inicio pasa a ser el activo, y la ventana, la
/// bandeja y la cámara en reposo lo siguen como al último usado.
pub fn select_startup(app: &AppHandle) -> Result<(), String> {
    select_startup_at(&preferences_path(app)?)
}

fn select_startup_at(path: &Path) -> Result<(), String> {
    let _store = lock_store()?;
    let mut store = read(path)?;
    let Some(id) = store.startup_profile_id.clone() else {
        return Ok(());
    };
    // Puede faltar si se editó el archivo a mano: se sigue con el último.
    if store.select(&id).is_err() {
        return Ok(());
    }
    write(path, &store)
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

    #[test]
    fn an_app_asks_for_its_profile_only_within_the_current_webcam() {
        let mut meeting = profile("reunion");
        meeting.apps = vec!["zoom".into()];
        let mut other_camera = profile("otra");
        other_camera.camera_path = "/dev/video2".into();
        other_camera.apps = vec!["discord".into()];
        let mut store = PreferencesStore {
            profiles: vec![profile("base"), meeting, other_camera],
            last_profile_id: Some("base".into()),
            ..PreferencesStore::default()
        };
        let wanted = |store: &PreferencesStore, app| {
            store.profile_for_app(app).map(|profile| profile.id.clone())
        };
        assert_eq!(wanted(&store, "zoom").as_deref(), Some("reunion"));
        assert_eq!(wanted(&store, "discord"), None);
        assert_eq!(wanted(&store, "chrome"), None);
        // Ya puesto: no se vuelve a aplicar.
        store.last_profile_id = Some("reunion".into());
        assert_eq!(wanted(&store, "zoom"), None);
        assert_eq!(wanted(&PreferencesStore::default(), "zoom"), None);

        let mut newcomer = profile("nuevo");
        newcomer.apps = vec!["zoom".into(), "discord".into()];
        store.claim_apps(&newcomer);
        assert!(store.profiles[1].apps.is_empty());
        // La de otra webcam conserva la suya.
        assert_eq!(store.profiles[2].apps, ["discord"]);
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
            apps: Vec::new(),
        }
    }

    #[test]
    fn maski_starts_with_the_only_startup_profile_which_cannot_be_deleted() {
        let directory =
            std::env::temp_dir().join(format!("maski-preferences-startup-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("profiles.json");
        let mut other_camera = profile("otra");
        other_camera.camera_path = "/dev/video2".into();
        let mut store = PreferencesStore {
            profiles: vec![profile("a"), profile("b"), other_camera],
            active_profile_ids: HashMap::from([("/dev/video0".into(), "b".into())]),
            last_profile_id: Some("b".into()),
            ..PreferencesStore::default()
        };
        // Sin marcar ninguno, se sigue con el último y no se reescribe nada.
        write(&path, &store).unwrap();
        let before = fs::read_to_string(&path).unwrap();
        select_startup_at(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), before);

        store.set_startup("a", true);
        write(&path, &store).unwrap();
        select_startup_at(&path).unwrap();
        let started = read(&path).unwrap();
        assert_eq!(started.last_profile_id.as_deref(), Some("a"));
        assert_eq!(started.active_profile_ids["/dev/video0"], "a");
        assert_eq!(started.startup_profile_id.as_deref(), Some("a"));
        assert!(store.check_removable(&store.profiles[0]).is_err());
        assert!(store.check_removable(&store.profiles[1]).is_ok());

        // Marcar otro libera el anterior; desmarcar uno que no lo es no cambia nada.
        store.set_startup("otra", true);
        store.set_startup("b", false);
        assert_eq!(store.startup_profile_id.as_deref(), Some("otra"));
        assert!(store.check_removable(&store.profiles[0]).is_ok());
        write(&path, &store).unwrap();
        select_startup_at(&path).unwrap();
        assert_eq!(
            read(&path).unwrap().active_profile_ids["/dev/video2"],
            "otra"
        );
        store.set_startup("otra", false);
        assert_eq!(store.startup_profile_id, None);

        store.startup_profile_id = Some("borrado".into());
        write(&path, &store).unwrap();
        select_startup_at(&path).unwrap();
        assert_eq!(read(&path).unwrap().last_profile_id.as_deref(), Some("b"));
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn reordering_keeps_the_profiles_of_other_webcams_in_place() {
        let mut other_camera = profile("otra");
        other_camera.camera_path = "/dev/video2".into();
        let mut store = PreferencesStore {
            profiles: vec![profile("a"), other_camera, profile("b"), profile("c")],
            last_profile_id: Some("a".into()),
            ..PreferencesStore::default()
        };
        let ids = |list: &[&str]| list.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let order = |store: &PreferencesStore| -> Vec<String> {
            store.profiles.iter().map(|item| item.id.clone()).collect()
        };
        store.reorder(&ids(&["c", "a", "b"])).unwrap();
        assert_eq!(order(&store), ["c", "otra", "a", "b"]);
        // La bandeja usa el mismo orden y el activo no cambia.
        let tray = store.tray_profiles();
        assert_eq!(tray.active.as_deref(), Some("a"));
        let listed: Vec<_> = tray.entries.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(listed, ["c", "a", "b"]);
        // Con uno que ya no existe o repetido no se pierde ninguno.
        for wrong in [ids(&["a", "borrado"]), ids(&["a", "a"])] {
            assert!(store.reorder(&wrong).is_err());
            assert_eq!(order(&store), ["c", "otra", "a", "b"]);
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
    fn the_tray_lists_the_profiles_of_the_active_camera() {
        let mut other_camera = profile("profile-2");
        other_camera.camera_path = "/dev/video2".into();
        let mut meet = profile("profile-3");
        meet.name = "Meet".into();
        let mut store = PreferencesStore {
            profiles: vec![profile("profile-1"), other_camera, meet],
            last_profile_id: Some("profile-3".into()),
            ..PreferencesStore::default()
        };
        let expected = vec![
            ("profile-1".to_string(), "Reunión".to_string()),
            ("profile-3".to_string(), "Meet".to_string()),
        ];
        assert_eq!(
            store.tray_profiles(),
            TrayProfiles {
                entries: expected.clone(),
                active: Some("profile-3".into())
            }
        );
        // Sin último perfil, el primero: el que arranca «Iniciar».
        store.last_profile_id = None;
        assert_eq!(store.tray_profiles().active.as_deref(), Some("profile-1"));
        assert_eq!(store.tray_profiles().entries, expected);
        store.last_profile_id = Some("profile-2".into());
        assert_eq!(
            store.tray_profiles().entries,
            [("profile-2".to_string(), "Reunión".to_string())]
        );
        assert_eq!(
            PreferencesStore::default().tray_profiles(),
            TrayProfiles::default()
        );
    }

    #[test]
    fn choosing_a_tray_profile_only_makes_it_active() {
        let directory =
            std::env::temp_dir().join(format!("maski-preferences-select-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join("profiles.json");
        let mut zoom = profile("profile-2");
        zoom.name = "Zoom".into();
        zoom.source = SourceKind::Veadotube;
        let store = PreferencesStore {
            profiles: vec![profile("profile-1"), zoom],
            active_profile_ids: HashMap::from([("/dev/video0".into(), "profile-1".into())]),
            last_profile_id: Some("profile-1".into()),
            ..PreferencesStore::default()
        };
        write(&path, &store).unwrap();
        let profiles = |path: &Path| -> serde_json::Value {
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(path).unwrap()).unwrap()
                ["profiles"]
                .clone()
        };
        let before = profiles(&path);

        let (selected, chosen) = select_at(&path, "profile-2").unwrap();
        assert_eq!(chosen.name, "Zoom");
        assert_eq!(chosen.source, SourceKind::Veadotube);
        assert_eq!(selected.last_profile_id.as_deref(), Some("profile-2"));
        assert_eq!(selected.active_profile_ids["/dev/video0"], "profile-2");
        let saved = read(&path).unwrap();
        assert_eq!(saved.last_profile_id.as_deref(), Some("profile-2"));
        assert_eq!(saved.active_profile_ids["/dev/video0"], "profile-2");
        assert_eq!(profiles(&path), before);

        // Un perfil borrado mientras el menú estaba abierto no cambia nada.
        let error = select_at(&path, "borrado").unwrap_err();
        assert!(error.contains("ya no existe"), "{error}");
        assert_eq!(
            read(&path).unwrap().last_profile_id.as_deref(),
            Some("profile-2")
        );
        fs::remove_dir_all(directory).unwrap();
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
