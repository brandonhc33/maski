import { MAX_PINNED, type BackgroundsController } from "../hooks/useBackgrounds";
import type { ProfilesController } from "../hooks/useProfiles";

/** Modo mini: el desenfoque y cuatro fondos. Los fijados van primero, siempre en
 *  el mismo sitio; los puestos libres incluyen el elegido. */
export function MiniBackgrounds({ profiles, library }: { profiles: ProfilesController; library: BackgroundsController }) {
  const { options, updateOptions } = profiles;
  const all = library.backgrounds.background;
  const pinned = library.pinned.flatMap((id) => all.find((item) => item.id === id) ?? []);
  const others = all.filter((item) => !library.pinned.includes(item.id));
  const free = MAX_PINNED - pinned.length;
  const chosen = options.mode === "image" ? others.findIndex((item) => item.id === options.backgroundId) : -1;
  const shown = [...pinned, ...(free > 0 && chosen >= free ? [...others.slice(0, free - 1), others[chosen]] : others.slice(0, free))];
  return <div className="mini-backgrounds" role="group" aria-label="Fondos">
    <button type="button" className="art-blur" aria-label="Desenfoque" title="Desenfoque" aria-pressed={options.mode === "blur"} onClick={() => updateOptions({ mode: "blur" })} />
    {shown.map((item) => <button key={item.id} type="button" aria-label={item.name} title={item.name} aria-pressed={options.mode === "image" && options.backgroundId === item.id}
      onClick={() => updateOptions({ mode: "image", backgroundId: item.id })}><img crossOrigin="anonymous" src={item.dataUrl} alt="" /></button>)}
  </div>;
}
