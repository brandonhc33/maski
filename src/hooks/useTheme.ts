import { useEffect, useState } from "react";

export type Theme = "system" | "dark" | "light";
const storageKey = "maski-theme";

function readTheme(): Theme {
  try {
    const saved = localStorage.getItem(storageKey);
    return saved === "light" || saved === "system" ? saved : "dark";
  } catch { return "dark"; }
}

/** Tema de la ventana. Es de este equipo, no del perfil: se guarda en el navegador. */
export function useTheme(): [Theme, (theme: Theme) => void] {
  const [theme, setTheme] = useState<Theme>(readTheme);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    try { localStorage.setItem(storageKey, theme); }
    catch { /* Sin almacenamiento, el tema dura lo que la ventana. */ }
  }, [theme]);
  return [theme, setTheme];
}
