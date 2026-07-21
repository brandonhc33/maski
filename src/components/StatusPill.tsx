type Props = {
  active: boolean;
  activeLabel: string;
  inactiveLabel: string;
};

export function StatusPill({ active, activeLabel, inactiveLabel }: Props) {
  return (
    <span className={`status-pill ${active ? "is-active" : ""}`}>
      <span className="status-dot" />
      {active ? activeLabel : inactiveLabel}
    </span>
  );
}
