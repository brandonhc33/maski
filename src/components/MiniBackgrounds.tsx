import type { BackgroundsController } from "../hooks/useBackgrounds";
import type { ProfilesController } from "../hooks/useProfiles";

/** Modo mini: el desenfoque y tres fondos, siempre con el elegido entre ellos. */
export function MiniBackgrounds({ profiles, library }: { profiles: ProfilesController; library: BackgroundsController }) {
  const { options, updateOptions } = profiles;
  const all = library.backgrounds.background;
  const chosen = options.mode === "image" ? all.findIndex((item) => item.id === options.backgroundId) : -1;
  const shown = chosen > 2 ? [...all.slice(0, 2), all[chosen]] : all.slice(0, 3);
  return <div className="mini-backgrounds" role="group" aria-label="Fondos">
    <button type="button" className="art-blur" aria-label="Desenfoque" title="Desenfoque" aria-pressed={options.mode === "blur"} onClick={() => updateOptions({ mode: "blur" })} />
    {shown.map((item) => <button key={item.id} type="button" aria-label={item.name} title={item.name} aria-pressed={options.mode === "image" && options.backgroundId === item.id}
      onClick={() => updateOptions({ mode: "image", backgroundId: item.id })}><img crossOrigin="anonymous" src={item.dataUrl} alt="" /></button>)}
  </div>;
}
