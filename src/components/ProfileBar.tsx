import { useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { CreateProfileDialog } from "./CreateProfileDialog";
import type { ProfilesController } from "../hooks/useProfiles";
import type { ModelDescriptor } from "../lib/types";

export function ProfileBar({ profiles, models }: { profiles: ProfilesController; models: ModelDescriptor[] }) {
  const [dialogOpen, setDialogOpen] = useState(false);
  const { activeProfileId, deviceProfiles, profileSaving, profileError } = profiles;
  return <><div className="profile-bar">
    <label className="profile-label">Perfil
      <select value={activeProfileId} onChange={(event) => profiles.changeProfile(event.target.value, models)} disabled={profileSaving || deviceProfiles.length === 0}>
        {!activeProfileId && <option value="">{deviceProfiles.length ? "Nuevo perfil" : "Sin perfil guardado"}</option>}
        {deviceProfiles.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
      </select>
    </label>
    <button className="field-refresh" onClick={() => setDialogOpen(true)} disabled={!profiles.camera.cameraPath || !profiles.camera.modelId || profileSaving}
      title="Crear perfil" aria-label="Crear perfil"><Plus size={14} /></button>
    <button className="field-refresh danger-icon" onClick={() => void profiles.removeProfile(models)} disabled={!activeProfileId || profileSaving}
      title="Eliminar perfil" aria-label="Eliminar perfil"><Trash2 size={14} /></button>
    <span className={profileError ? "field-error autosave-state" : "autosave-state"} role={profileError ? "alert" : "status"}
      title={profileError || "Todos los cambios de esta cámara se guardan en el perfil."}>
      {profileError ? "Error al guardar" : profileSaving ? "Guardando…" : "Autoguardado"}
    </span>
  </div>
    {dialogOpen && <CreateProfileDialog onCreate={profiles.createProfile} onClose={() => setDialogOpen(false)} error={profileError} />}
  </>;
}
