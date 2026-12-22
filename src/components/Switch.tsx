import { useId, type ReactNode } from "react";

type Props = { label: string; checked: boolean; onChange: (checked: boolean) => void; help?: ReactNode; disabled?: boolean; title?: string };

/** Interruptor con su ayuda debajo: toda la fila responde al clic. */
export function Switch({ label, checked, onChange, help, disabled = false, title }: Props) {
  const id = useId();
  return <button type="button" role="switch" className="switch-row" aria-checked={checked} aria-labelledby={`${id}-label`}
    aria-describedby={help ? `${id}-help` : undefined} disabled={disabled} title={title} onClick={() => onChange(!checked)}>
    <span className="switch-text"><strong id={`${id}-label`}>{label}</strong>{help && <small id={`${id}-help`}>{help}</small>}</span>
    <span className="switch-track" aria-hidden="true"><i /></span>
  </button>;
}
