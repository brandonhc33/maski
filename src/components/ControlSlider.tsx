import { useId, type CSSProperties } from "react";

type Props = { label: string; value: number; onChange: (value: number) => void; min?: number; max?: number; help?: string; disabled?: boolean };

export function ControlSlider({ label, value, onChange, min = 0, max = 100, help, disabled = false }: Props) {
  const id = useId();
  const fill = { "--fill": `${(value - min) / (max - min) * 100}%` } as CSSProperties;
  return <label className="control-slider" htmlFor={id}>
    <span className="range-header"><span id={`${id}-label`}>{label}</span><output htmlFor={id}>{value}%</output></span>
    <input id={id} aria-labelledby={`${id}-label`} aria-describedby={help ? `${id}-help` : undefined} style={fill}
      type="range" min={min} max={max} step="5" value={value} disabled={disabled} onChange={(event) => onChange(Number(event.target.value))} />
    {help && <small id={`${id}-help`}>{help}</small>}
  </label>;
}
