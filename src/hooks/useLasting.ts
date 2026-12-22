import { useEffect, useState } from "react";

/** Tiempo a partir del que una espera merece mostrarse. Igual que en `button:disabled`. */
const NOTICEABLE_MS = 200;

/** `active`, pero sólo si dura: un aviso que aparece un instante parpadea. */
export function useLasting(active: boolean) {
  const [lasting, setLasting] = useState(false);
  useEffect(() => {
    if (!active) return;
    const timer = window.setTimeout(() => setLasting(true), NOTICEABLE_MS);
    return () => { window.clearTimeout(timer); setLasting(false); };
  }, [active]);
  return active && lasting;
}
