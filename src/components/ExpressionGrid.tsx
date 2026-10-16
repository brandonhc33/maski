import { Smile } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";

/** Expresiones del avatar de veadotube: un clic la activa en veadotube. */
export function ExpressionGrid({ runtime }: { runtime: EngineController }) {
  const { expressions, expressionError, changeExpression } = runtime;
  const groups = expressions.groups.filter((group) => group.expressions.length > 0);
  return <div className="field-group expression-picker">
    <span className="field-header"><span><Smile size={13} /> Expresión</span></span>
    {groups.map((group) => <div key={group.id} className="expression-group">
      {/* mini tiene un solo nodo; veadotube completo puede tener varios. */}
      {groups.length > 1 && <span className="expression-group-name">{group.name}</span>}
      <div className="expression-grid" role="group" aria-label={groups.length > 1 ? `Expresiones: ${group.name}` : "Expresiones de veadotube"}>
        {group.expressions.map((expression) => {
          const active = group.current === expression.id;
          return <button key={expression.id} type="button" className={active ? "expression-item active" : "expression-item"}
            aria-pressed={active} title={expression.name} onClick={() => { if (!active) void changeExpression(group.id, expression.id); }}>
            {expression.thumbnail
              ? <img src={expression.thumbnail} alt="" decoding="async" />
              : <span className="expression-placeholder" aria-hidden="true"><Smile size={20} /></span>}
            <span className="expression-name">{expression.name}</span>
          </button>;
        })}
      </div>
    </div>)}
    {expressions.message && <small role="status" className="field-help">{expressions.message}</small>}
    {expressionError && <p role="alert" className="field-error">{expressionError}</p>}
  </div>;
}
