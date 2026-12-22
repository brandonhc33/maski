import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { deleteProfile, errorMessage, reorderProfiles, saveProfile, setProcessingOptions } from "../lib/api";
import { createProcessingOptions } from "../lib/processingOptions";
import type { BackgroundAsset, CameraProfile, EngineStatus, ModelDescriptor, PreferencesStore, ProcessingOptions, SourceKind, SystemStatus, VideoDevice } from "../lib/types";

export type CameraSettings = { cameraPath: string; resolution: string; fps: string; modelId: string };

export function useProfiles() {
  const [camera, setCamera] = useState<CameraSettings>({ cameraPath: "", resolution: "1280x720", fps: "30", modelId: "" });
  const [options, setOptions] = useState(createProcessingOptions);
  const [knownDevices, setKnownDevices] = useState<VideoDevice[]>([]);
  const [profiles, setProfiles] = useState<CameraProfile[]>([]);
  const [activeProfileId, setActiveProfileId] = useState("");
  const [startupProfileId, setStartupProfileId] = useState("");
  const [ready, setReady] = useState(false);
  const [profileSaving, setProfileSaving] = useState(false);
  const [profileError, setProfileError] = useState("");
  const [optionsError, setOptionsError] = useState("");
  // Sin perfil se elige el primer fondo cuando termina de cargar la biblioteca.
  const backgroundDefaultPending = useRef(false);
  const autosaveTimer = useRef<number | undefined>(undefined);
  // Cada aplicación de un perfil, para que useEngine ponga su fuente y su expresión.
  const [appliedProfile, setAppliedProfile] = useState<{ profile: CameraProfile } | null>(null);
  const initialized = useRef(false);
  // Perfiles puestos en uso: un autoguardado que termina después de elegir otro
  // no vuelve a marcar el anterior.
  const selections = useRef(0);
  const lastSave = useRef<Promise<unknown>>(Promise.resolve());

  /** De uno en uno: ninguna respuesta trae un catálogo anterior al que ya se ve. */
  function inOrder<T>(save: () => Promise<T>): Promise<T> {
    const result = lastSave.current.then(save);
    lastSave.current = result.catch(() => undefined);
    return result;
  }

  const applyStore = useCallback((store: PreferencesStore) => {
    setProfiles(store.profiles);
    setStartupProfileId(store.startupProfileId ?? "");
  }, []);
  const updateOptions = useCallback((patch: Partial<ProcessingOptions>) => {
    setOptions((current) => createProcessingOptions({ ...current, ...patch }));
  }, []);
  const updateCamera = useCallback((patch: Partial<CameraSettings>) => {
    setCamera((current) => Object.entries(patch).every(([key, value]) => current[key as keyof CameraSettings] === value) ? current : { ...current, ...patch });
  }, []);
  const applyProfile = useCallback((profile: CameraProfile, models: ModelDescriptor[], applySource = true) => {
    selections.current += 1;
    setActiveProfileId(profile.id);
    setCamera((current) => ({
      cameraPath: profile.cameraPath,
      resolution: `${profile.width}x${profile.height}`,
      fps: String(profile.fps),
      modelId: models.some((model) => model.id === profile.modelId && model.available && model.compatible)
        ? profile.modelId : current.modelId,
    }));
    const options = createProcessingOptions(profile);
    setOptions(options);
    if (applySource) setAppliedProfile({ profile: { ...profile, ...options } });
  }, []);

  const initialize = useCallback((store: PreferencesStore, devices: VideoDevice[], models: ModelDescriptor[], system: SystemStatus, engine: EngineStatus) => {
    const physical = devices.filter((device) => !device.isVirtual);
    const last = store.profiles.find((profile) => profile.id === store.lastProfileId);
    const cameraPath = [engine.selectedCamera, last?.cameraPath, physical[0]?.path]
      .find((path): path is string => Boolean(path && physical.some((device) => device.path === path))) ?? "";
    const profile = store.profiles.find((item) => item.id === store.activeProfileIds[cameraPath])
      ?? (last?.cameraPath === cameraPath ? last : undefined);
    const modelId = models.find((model) => model.id === system.activeModelId && model.available && model.compatible)?.id
      ?? models.find((model) => model.active && model.available && model.compatible)?.id
      ?? models.find((model) => model.available && model.compatible)?.id ?? "";
    setKnownDevices(devices);
    applyStore(store);
    setCamera((current) => ({ ...current, cameraPath, modelId }));
    backgroundDefaultPending.current = !profile;
    // Al abrir Maski se aplica el perfil entero; «Actualizar todo» no vuelve a
    // cambiar la fuente ni la expresión.
    if (profile) applyProfile(profile, models, !initialized.current);
    else setActiveProfileId("");
    initialized.current = true;
    setReady(true);
  }, [applyProfile, applyStore]);
  /** La bandeja eligió un perfil y Rust ya aplicó su fuente y su expresión. */
  const followTrayProfile = useCallback((store: PreferencesStore, models: ModelDescriptor[]) => {
    const profile = store.profiles.find((item) => item.id === store.lastProfileId);
    applyStore(store);
    if (profile) applyProfile(profile, models, false);
  }, [applyProfile, applyStore]);
  const reconcileBackgrounds = useCallback((backgrounds: BackgroundAsset[]) => {
    if (!backgroundDefaultPending.current) return;
    backgroundDefaultPending.current = false;
    setOptions((current) => createProcessingOptions({ ...current, backgroundId: backgrounds.some((asset) => asset.id === current.backgroundId) ? current.backgroundId : backgrounds[0]?.id ?? null }));
  }, []);

  function currentProfile(id: string, name: string, apps: string[]): CameraProfile {
    const [width, height] = camera.resolution.split("x").map(Number);
    return { ...options, id, name, apps, cameraPath: camera.cameraPath, width, height, fps: Number(camera.fps), modelId: camera.modelId };
  }

  async function persistCurrentProfile(devices: VideoDevice[]) {
    if (!camera.cameraPath || !camera.modelId) return;
    const existing = profiles.find((profile) => profile.id === activeProfileId && profile.cameraPath === camera.cameraPath);
    const name = devices.find((device) => device.path === camera.cameraPath)?.name ?? camera.cameraPath;
    const profile = currentProfile(existing?.id ?? "", existing?.name ?? `Predeterminado · ${name}`, existing?.apps ?? []);
    const selection = selections.current;
    await inOrder(async () => {
      const store = await saveProfile(profile);
      applyStore(store);
      if (selection === selections.current) setActiveProfileId(store.lastProfileId ?? "");
    });
  }

  // Ocurre tras cada cambio: no bloquea ni cambia ningún control, porque se
  // vería como un parpadeo.
  async function autosave() {
    window.clearTimeout(autosaveTimer.current);
    autosaveTimer.current = undefined;
    try {
      await persistCurrentProfile(knownDevices);
      setProfileError("");
    } catch (error) { setProfileError(errorMessage(error, "No se pudo guardar el perfil.")); }
  }
  /** Lo que se cambió justo antes de elegir otro perfil queda guardado en el suyo. */
  function flushAutosave() {
    if (autosaveTimer.current !== undefined) void autosave();
  }
  // El temporizador lee el catálogo más reciente sin volver a guardar al recibirlo.
  const onAutosave = useEffectEvent(() => void autosave());
  useEffect(() => {
    if (!ready || !camera.cameraPath || !camera.modelId) return;
    const timer = window.setTimeout(() => onAutosave(), 450);
    autosaveTimer.current = timer;
    return () => window.clearTimeout(timer);
  }, [ready, camera, options, activeProfileId]);

  // Como mucho un envío cada 60 ms, siempre con los últimos ajustes: arrastrar
  // un deslizador se ve en vivo en lugar de esperar a que se detenga.
  const optionsTimer = useRef(0);
  const optionsSent = useRef(0);
  const sendOptions = useEffectEvent(() => {
    optionsTimer.current = 0;
    const sent = ++optionsSent.current;
    void setProcessingOptions(options).then(() => {
      if (sent === optionsSent.current) setOptionsError("");
    }).catch((error) => {
      if (sent === optionsSent.current) setOptionsError(error instanceof Error ? error.message : String(error));
    });
  });
  useEffect(() => {
    if (ready && !optionsTimer.current) optionsTimer.current = window.setTimeout(() => sendOptions(), 60);
  }, [ready, options]);
  useEffect(() => () => { window.clearTimeout(optionsTimer.current); optionsTimer.current = 0; }, []);

  const reconcileDevices = useCallback((devices: VideoDevice[]) => {
    setKnownDevices(devices);
    const physical = devices.filter((device) => !device.isVirtual);
    setCamera((current) => physical.some((device) => device.path === current.cameraPath)
      || (!current.cameraPath && !physical.length) ? current : { ...current, cameraPath: physical[0]?.path ?? "" });
  }, []);

  /** `source` sustituye la fuente del perfil de esa cámara; devuelve si se aplicó un perfil. */
  function changeCamera(cameraPath: string, models: ModelDescriptor[], source?: SourceKind) {
    flushAutosave();
    const preferred = profiles.find((profile) => profile.id === activeProfileId && profile.cameraPath === cameraPath)
      ?? profiles.find((profile) => profile.cameraPath === cameraPath);
    if (preferred) {
      applyProfile(source ? { ...preferred, source } : preferred, models);
      return true;
    }
    selections.current += 1;
    updateCamera({ cameraPath });
    setActiveProfileId("");
    return false;
  }
  function changeProfile(profileId: string, models: ModelDescriptor[]) {
    const profile = profiles.find((item) => item.id === profileId);
    if (!profile) return;
    flushAutosave();
    applyProfile(profile, models);
  }
  /** `ids`: los de la webcam en uso; los de otras conservan su puesto. */
  async function moveProfiles(ids: string[]) {
    const ordered = ids.flatMap((id) => profiles.find((profile) => profile.id === id) ?? []);
    setProfiles(profiles.map((profile) => ids.includes(profile.id) ? ordered.shift() ?? profile : profile));
    setProfileError("");
    try {
      const store = await inOrder(() => reorderProfiles(ids));
      if (store) applyStore(store);
    } catch (error) {
      setProfiles(profiles);
      setProfileError(errorMessage(error, "No se pudo guardar el orden de los perfiles."));
    }
  }
  async function createProfile(name: string, apps: string[], startup: boolean): Promise<boolean> {
    if (!name.trim()) return false;
    if (!camera.cameraPath || !camera.modelId) {
      setProfileError("Selecciona una cámara y un modelo antes de crear el perfil.");
      return false;
    }
    setProfileSaving(true);
    setProfileError("");
    try {
      const store = await inOrder(() => saveProfile(currentProfile("", name.trim(), apps), startup));
      applyStore(store);
      selections.current += 1;
      setActiveProfileId(store.lastProfileId ?? "");
      return true;
    } catch (error) {
      setProfileError(errorMessage(error, "No se pudo crear el perfil."));
      return false;
    }
    finally { setProfileSaving(false); }
  }
  async function editProfile(profileId: string, name: string, apps: string[], startup: boolean): Promise<boolean> {
    if (!name.trim() || profileSaving) return false;
    const profile = profiles.find((item) => item.id === profileId && item.cameraPath === camera.cameraPath);
    if (!profile || profileId !== activeProfileId) {
      setProfileError("El perfil seleccionado ya no está disponible para esta cámara.");
      return false;
    }
    // El guardado incluye los ajustes actuales y reemplaza el autoguardado pendiente.
    window.clearTimeout(autosaveTimer.current);
    autosaveTimer.current = undefined;
    setProfileSaving(true);
    setProfileError("");
    try {
      const updated = currentProfile(profile.id, name.trim(), apps);
      const store = await inOrder(() => saveProfile({ ...updated, modelId: updated.modelId || profile.modelId }, startup));
      applyStore(store);
      return true;
    } catch (error) {
      setProfileError(errorMessage(error, "No se pudo editar el perfil."));
      return false;
    }
    finally { setProfileSaving(false); }
  }
  async function removeProfile(models: ModelDescriptor[]): Promise<boolean> {
    const profile = profiles.find((item) => item.id === activeProfileId);
    if (!profile || !window.confirm(`¿Eliminar el perfil “${profile.name}”?`)) return false;
    setProfileSaving(true);
    setProfileError("");
    try {
      const store = await inOrder(() => deleteProfile(profile.id));
      applyStore(store);
      const fallback = store.profiles.find((item) => item.id === store.activeProfileIds[camera.cameraPath])
        ?? store.profiles.find((item) => item.cameraPath === camera.cameraPath);
      if (fallback) applyProfile(fallback, models);
      else setActiveProfileId("");
      return true;
    } catch (error) {
      setProfileError(errorMessage(error, "No se pudo eliminar el perfil."));
      return false;
    }
    finally { setProfileSaving(false); }
  }

  return { camera, options, updateOptions, updateCamera, initialize, followTrayProfile, reconcileBackgrounds, reconcileDevices, persistCurrentProfile, changeCamera, changeProfile, createProfile, editProfile, removeProfile, moveProfiles,
    profiles, activeProfileId, startupProfileId, appliedProfile, profileSaving, profileError, optionsError, deviceProfiles: profiles.filter((profile) => profile.cameraPath === camera.cameraPath) };
}
export type ProfilesController = ReturnType<typeof useProfiles>;
