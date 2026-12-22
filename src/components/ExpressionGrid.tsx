import { Smile } from "lucide-react";
import type { EngineController } from "../hooks/useEngine";
import type { ExpressionGroup } from "../lib/types";

function ExpressionButtons({ group, label, runtime }: { group: ExpressionGroup; label: string; runtime: EngineController }) {
  // Sin ninguna miniatura, el hueco de la imagen sobra: basta el nombre.
  const pictured = group.expressions.some((expression) => expression.thumbnail);
  return <div className={pictured ? "expression-grid" : "expression-grid is-text"} role="group" aria-label={label}>
    {group.expressions.map((expression) => {
      const active = group.current === expression.id;
      return <button key={expression.id} type="button" className="expression-item"
        aria-pressed={active} title={expression.name} onClick={() => { if (!active) void runtime.changeExpression(group.id, expression.id); }}>
        {expression.thumbnail
          ? <img src={expression.thumbnail} alt="" decoding="async" />
          : pictured && <span className="expression-placeholder" aria-hidden="true"><Smile size={20} /></span>}
        <span className="expression-name">{expression.name}</span>
      </button>;
    })}
  </div>;
}

/** Expresiones del avatar de veadotube: un clic la activa en veadotube. */
export function ExpressionGrid({ runtime, mini = false }: { runtime: EngineController; mini?: boolean }) {
  const { expressions, expressionError } = runtime;
  const groups = expressions.groups.filter((group) => group.expressions.length > 0);
  return <div className={mini ? "expression-picker mini-expressions" : "expression-picker"}>
    {!mini && <h2>Expresión</h2>}
    {groups.map((group) => <div key={group.id} className="expression-group">
      {/* mini tiene un solo nodo; veadotube completo puede tener varios. */}
      {groups.length > 1 && <span className="expression-group-name">{group.name}</span>}
      <ExpressionButtons group={group} runtime={runtime} label={groups.length > 1 ? `Expresiones: ${group.name}` : "Expresiones de veadotube"} />
    </div>)}
    {expressions.message && <small role="status" className="field-help">{expressions.message}</small>}
    {expressionError && <p role="alert" className="field-error">{expressionError}</p>}
  </div>;
}
