import { useState } from "react";
import { Pencil, Plus, Trash2 } from "lucide-react";
import { ProfileDialog } from "./ProfileDialog";
import type { ProfilesController } from "../hooks/useProfiles";
import type { ModelDescriptor } from "../lib/types";

export function ProfileBar({ profiles, models }: { profiles: ProfilesController; models: ModelDescriptor[] }) {
  const [dialog, setDialog] = useState<{ mode: "create" | "edit"; name: string; profileId: string } | null>(null);
  const { activeProfileId, deviceProfiles, profileSaving, profileError } = profiles;
  const activeProfile = deviceProfiles.find((profile) => profile.id === activeProfileId);
  return <><div className="profile-bar">
    <label className="profile-label">Perfil
      <select value={activeProfileId} onChange={(event) => profiles.changeProfile(event.target.value, models)} disabled={profileSaving || deviceProfiles.length === 0}>
        {!activeProfileId && <option value="">{deviceProfiles.length ? "Nuevo perfil" : "Sin perfil guardado"}</option>}
        {deviceProfiles.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
      </select>
    </label>
    <button className="field-refresh" onClick={() => activeProfile && setDialog({ mode: "edit", name: activeProfile.name, profileId: activeProfile.id })} disabled={!activeProfile || profileSaving}
      title="Editar perfil" aria-label="Editar perfil"><Pencil size={14} /></button>
    <button className="field-refresh" onClick={() => setDialog({ mode: "create", name: "Reunión", profileId: "" })} disabled={!profiles.camera.cameraPath || !profiles.camera.modelId || profileSaving}
      title="Crear perfil" aria-label="Crear perfil"><Plus size={14} /></button>
    <button className="field-refresh danger-icon" onClick={() => void profiles.removeProfile(models)} disabled={!activeProfileId || profileSaving}
      title="Eliminar perfil" aria-label="Eliminar perfil"><Trash2 size={14} /></button>
    <span className={profileError ? "field-error autosave-state" : "autosave-state"} role={profileError ? "alert" : "status"}
      title={profileError || "Todos los cambios de esta cámara se guardan en el perfil."}>
      {profileError ? "Error al guardar" : profileSaving ? "Guardando…" : "Autoguardado"}
    </span>
  </div>
    {dialog && <ProfileDialog mode={dialog.mode} initialName={dialog.name}
      onSave={dialog.mode === "edit" ? (name) => profiles.editProfile(dialog.profileId, name) : profiles.createProfile}
      onClose={() => setDialog(null)} error={profileError} saving={profileSaving} />}
  </>;
}
