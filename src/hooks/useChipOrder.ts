import { useEffect, useEffectEvent, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";

/** Distancia a partir de la que pulsar deja de ser un clic. */
const DRAG_THRESHOLD = 6;

/**
 * Orden de una fila de botones, que se cambia arrastrándolos o con Alt y las
 * flechas. Con eventos de puntero: en Tauri, el arrastre nativo es de los archivos.
 */
export function useChipOrder(ids: string[], onReorder: (ids: string[]) => void) {
  const listRef = useRef<HTMLElement>(null);
  const press = useRef<{ id: string; x: number } | null>(null);
  // El clic que llega al soltar un arrastre no elige el perfil.
  const suppressClick = useRef(false);
  const [drag, setDrag] = useState<{ id: string; order: string[] } | null>(null);
  const [pressed, setPressed] = useState(false);

  const finish = useEffectEvent((commit: boolean) => {
    if (commit && drag && drag.order.join() !== ids.join()) onReorder(drag.order);
    press.current = null;
    setPressed(false);
    setDrag(null);
  });
  const move = useEffectEvent((x: number) => {
    const start = press.current;
    if (!start || !listRef.current || (!drag && Math.abs(x - start.x) < DRAG_THRESHOLD)) return;
    suppressClick.current = true;
    const others = [...listRef.current.children].flatMap((chip) => {
      const id = chip instanceof HTMLElement ? chip.dataset.profile : undefined;
      if (!id || id === start.id) return [];
      const box = chip.getBoundingClientRect();
      return [{ id, middle: box.left + box.width / 2 }];
    });
    const index = others.filter((chip) => chip.middle < x).length;
    const order = others.map((chip) => chip.id);
    order.splice(index, 0, start.id);
    if (drag?.order.join() !== order.join()) setDrag({ id: start.id, order });
  });

  // En la ventana y no en el botón: al cambiar de sitio perdería la captura.
  useEffect(() => {
    if (!pressed) return;
    const onMove = (event: globalThis.PointerEvent) => move(event.clientX);
    const onUp = () => finish(true);
    const onCancel = () => finish(false);
    const onKey = (event: globalThis.KeyboardEvent) => { if (event.key === "Escape") finish(false); };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      window.removeEventListener("keydown", onKey);
    };
  }, [pressed]);

  function chipProps(id: string) {
    return {
      onPointerDown: (event: PointerEvent) => {
        suppressClick.current = false;
        if (event.button !== 0 || ids.length < 2) return;
        press.current = { id, x: event.clientX };
        setPressed(true);
      },
      onKeyDown: (event: KeyboardEvent) => {
        const step = event.key === "ArrowLeft" ? -1 : event.key === "ArrowRight" ? 1 : 0;
        const from = ids.indexOf(id);
        const to = from + step;
        if (!event.altKey || !step || to < 0 || to >= ids.length) return;
        event.preventDefault();
        const order = ids.filter((item) => item !== id);
        order.splice(to, 0, id);
        onReorder(order);
      },
    };
  }
  /** Si el clic en curso es el final de un arrastre. */
  function endsDrag() {
    const ended = suppressClick.current;
    suppressClick.current = false;
    return ended;
  }
  return { listRef, order: drag?.order ?? ids, draggingId: drag?.id, chipProps, endsDrag };
}
