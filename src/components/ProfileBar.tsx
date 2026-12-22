import { useState } from "react";
import { Pencil, Plus } from "lucide-react";
import { ProfileDialog } from "./ProfileDialog";
import type { ProfilesController } from "../hooks/useProfiles";
import type { ModelDescriptor } from "../lib/types";

export function ProfileBar({ profiles, models, currentApp }: { profiles: ProfilesController; models: ModelDescriptor[]; currentApp?: string | null }) {
  const [dialog, setDialog] = useState<{ mode: "create" | "edit"; name: string; apps: string[]; profileId: string } | null>(null);
  const { activeProfileId, deviceProfiles, profileSaving, profileError } = profiles;
  const activeProfile = deviceProfiles.find((profile) => profile.id === activeProfileId);
  return <><div className="profile-bar">
    <nav className="profile-chips" aria-label="Perfiles">
      {deviceProfiles.map((profile) => <button key={profile.id} type="button" className="profile-chip" data-profile={profile.id} aria-pressed={profile.id === activeProfileId}
        onClick={() => { if (profile.id !== activeProfileId) profiles.changeProfile(profile.id, models); }} disabled={profileSaving}>{profile.name}</button>)}
      {!deviceProfiles.length && <span className="profile-empty">Sin perfiles</span>}
    </nav>
    <button className="icon-button" onClick={() => activeProfile && setDialog({ mode: "edit", name: activeProfile.name, apps: activeProfile.apps ?? [], profileId: activeProfile.id })} disabled={!activeProfile || profileSaving}
      title="Cambiar el nombre, las apps que lo activan o eliminar el perfil" aria-label="Editar perfil"><Pencil size={16} /></button>
    <button className="icon-button" onClick={() => setDialog({ mode: "create", name: "Reunión", apps: [], profileId: "" })} disabled={!profiles.camera.cameraPath || !profiles.camera.modelId || profileSaving}
      title="Guardar los ajustes actuales como perfil nuevo" aria-label="Crear perfil"><Plus size={18} /></button>
    <span className={profileError ? "field-error autosave-state" : "autosave-state"} role={profileError ? "alert" : "status"}
      title={profileError || "Todos los cambios de esta cámara se guardan en el perfil."}>
      {profileError ? "Error al guardar" : profileSaving ? "Guardando…" : "Los cambios se guardan solos"}
    </span>
  </div>
    {dialog && <ProfileDialog mode={dialog.mode} initialName={dialog.name} initialApps={dialog.apps} currentApp={currentApp}
      onSave={dialog.mode === "edit" ? (name, apps) => profiles.editProfile(dialog.profileId, name, apps) : profiles.createProfile}
      onDelete={dialog.mode === "edit" ? () => profiles.removeProfile(models) : undefined}
      onClose={() => setDialog(null)} error={profileError} saving={profileSaving} />}
  </>;
}
