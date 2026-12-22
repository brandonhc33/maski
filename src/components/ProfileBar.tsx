import { useState } from "react";
import { Pencil, Pin, Plus } from "lucide-react";
import { ProfileDialog } from "./ProfileDialog";
import { useChipOrder } from "../hooks/useChipOrder";
import type { ProfilesController } from "../hooks/useProfiles";
import type { ModelDescriptor } from "../lib/types";

export function ProfileBar({ profiles, models, currentApp }: { profiles: ProfilesController; models: ModelDescriptor[]; currentApp?: string | null }) {
  const [dialog, setDialog] = useState<{ mode: "create" | "edit"; name: string; apps: string[]; profileId: string } | null>(null);
  const { activeProfileId, startupProfileId, deviceProfiles, profileSaving, profileError } = profiles;
  const startupName = profiles.profiles.find((profile) => profile.id === startupProfileId)?.name;
  const activeProfile = deviceProfiles.find((profile) => profile.id === activeProfileId);
  const { listRef, order, draggingId, chipProps, endsDrag } = useChipOrder(deviceProfiles.map((profile) => profile.id), (ids) => void profiles.moveProfiles(ids));
  const chips = order.flatMap((id) => deviceProfiles.find((profile) => profile.id === id) ?? []);
  function chipTitle(id: string) {
    const parts = [id === startupProfileId && "Maski se abre con este perfil.", chips.length > 1 && "Arrastra para cambiar el orden."];
    return parts.filter(Boolean).join(" ") || undefined;
  }
  return <><div className="profile-bar">
    <nav ref={listRef} className={draggingId ? "profile-chips is-sorting" : "profile-chips"} aria-label="Perfiles">
      {chips.map((profile) => <button key={profile.id} type="button" {...chipProps(profile.id)} className={profile.id === draggingId ? "profile-chip is-dragging" : "profile-chip"} data-profile={profile.id} aria-pressed={profile.id === activeProfileId}
        title={chipTitle(profile.id)}
        onClick={() => { if (!endsDrag() && profile.id !== activeProfileId) profiles.changeProfile(profile.id, models); }} disabled={profileSaving}>{profile.id === startupProfileId && <Pin size={13} aria-hidden="true" />}{profile.name}</button>)}
      {!deviceProfiles.length && <span className="profile-empty">Sin perfiles</span>}
    </nav>
    <button className="icon-button" onClick={() => activeProfile && setDialog({ mode: "edit", name: activeProfile.name, apps: activeProfile.apps ?? [], profileId: activeProfile.id })} disabled={!activeProfile || profileSaving}
      title="Cambiar el nombre, el perfil de inicio, las apps que lo activan o eliminar el perfil" aria-label="Editar perfil"><Pencil size={16} /></button>
    <button className="icon-button" onClick={() => setDialog({ mode: "create", name: "Reunión", apps: [], profileId: "" })} disabled={!profiles.camera.cameraPath || !profiles.camera.modelId || profileSaving}
      title="Guardar los ajustes actuales como perfil nuevo" aria-label="Crear perfil"><Plus size={18} /></button>
    <span className={profileError ? "field-error autosave-state" : "autosave-state"} role={profileError ? "alert" : "status"}
      title={profileError || "Todos los cambios de esta cámara se guardan en el perfil."}>
      {profileError ? "Error al guardar" : profileSaving ? "Guardando…" : "Los cambios se guardan solos"}
    </span>
  </div>
    {dialog && <ProfileDialog mode={dialog.mode} initialName={dialog.name} initialApps={dialog.apps} currentApp={currentApp}
      initialStartup={dialog.mode === "edit" && dialog.profileId === startupProfileId} startupName={startupName}
      onSave={dialog.mode === "edit" ? (name, apps, startup) => profiles.editProfile(dialog.profileId, name, apps, startup) : profiles.createProfile}
      onDelete={dialog.mode === "edit" ? () => profiles.removeProfile(models) : undefined}
      onClose={() => setDialog(null)} error={profileError} saving={profileSaving} />}
  </>;
}

/** Los mismos perfiles en el ancho del modo mini; crear y editar quedan en la ventana completa. */
export function ProfileSelect({ profiles, models }: { profiles: ProfilesController; models: ModelDescriptor[] }) {
  const { activeProfileId, deviceProfiles, profileSaving, profileError } = profiles;
  if (!deviceProfiles.length) return null;
  const active = deviceProfiles.find((profile) => profile.id === activeProfileId);
  return <select className="profile-select" aria-label="Perfil" title={profileError || active?.name} value={active?.id ?? ""}
    onChange={(event) => profiles.changeProfile(event.target.value, models)} disabled={profileSaving}>
    {!active && <option value="" disabled>Elegir perfil</option>}
    {deviceProfiles.map((profile) => <option key={profile.id} value={profile.id}>{profile.name}</option>)}
  </select>;
}
