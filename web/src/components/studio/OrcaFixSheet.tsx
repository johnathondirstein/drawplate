import { problemHead, wholeFileProblem, type OrcaRecipe } from '../../lib/drawplate';
import { capText, fixRecipe, reviewCheck, type Check } from '../CheckMode';
import { Copy } from '../Inspector';

const sameSetting = (a: OrcaRecipe | undefined, b: OrcaRecipe) =>
  a?.start === b.start && a?.breadcrumb === b.breadcrumb && a?.setting === b.setting;

/** Where one setting is and what to put there. The last one also gets back to Print Plate. */
function Recipe({ recipe, value, last }: { recipe: OrcaRecipe; value: boolean; last: boolean }) {
  const number = /^[\d.]+$/.test(recipe.copyValue);
  return (
    <section className="stack">
      <h3 className="label">{recipe.action}</h3>
      {value && recipe.copyValue && (
        <div className="copy-line">
          <code className={number ? 'big-number' : undefined}>{recipe.copyValue}</code>
          <Copy
            key={recipe.copyValue}
            value={recipe.copyValue}
            label={number ? 'Copy value' : 'Copy line'}
          />
        </div>
      )}
      <ol className="steps">
        {recipe.start && (
          <li>
            <span>{recipe.start}</span>
          </li>
        )}
        <li>
          <span>
            Go to <strong>{recipe.breadcrumb}</strong>. {recipe.setting}.
          </span>
        </li>
        {last && (
          <li>
            <span>
              Click <strong>Slice Plate</strong>, export the new slice and drop it here to check it. Then{' '}
              <strong>Print Plate</strong> as usual.
            </span>
          </li>
        )}
      </ol>
    </section>
  );
}

/** How to fix a failing print in Snapmaker Orca, one short recipe for each setting to change. */
export function OrcaFixSheet({ check }: { check: Check }) {
  const { selected } = check;
  const { failed, report, recipes: all, markers, flow } = reviewCheck(check);
  if (!failed || !report) return null;
  // A new export replaces the whole file, so no other step matters before it.
  const whole = wholeFileProblem(markers);
  const recipes = whole ? [fixRecipe(whole, report)] : all;
  // The bench already shows the number for a melt jam, large and ready to copy.
  const onBench = flow && selected ? fixRecipe(selected, report) : undefined;
  const soft =
    flow && selected && report.headPolymers[problemHead(selected, report) - 1] === 'TPU';
  return (
    <section className="row" aria-labelledby="orca-title">
      <div className="row-head">
        <h2 id="orca-title">Next in Snapmaker Orca</h2>
        <p>Fix it at the source, so Print Plate works as usual.</p>
      </div>
      <div className="stack">
        {recipes.length ? (
          recipes.map((recipe, i) => (
            <Recipe
              key={[recipe.start, recipe.breadcrumb, recipe.setting].join('|')}
              recipe={recipe}
              value={!sameSetting(onBench, recipe)}
              last={i === recipes.length - 1}
            />
          ))
        ) : (
          <p>
            Check your nozzle and filament settings in Snapmaker Orca, slice again, then drop the new
            file here.
          </p>
        )}
        {onBench?.copyValue && !whole && (
          <p className="small muted">
            {onBench.copyValue} is 5% under the {capText(flow?.cap ?? 0)} cap, for margin.
          </p>
        )}
        {soft && !whole && (
          <p className="small muted">
            Flow caps for TPU: TPU 95A is 4.20 mm³/s on a 0.6&nbsp;mm nozzle and 3.50 on
            0.4&nbsp;mm. TPU 90A and most Generic TPU presets are held to 3.20. High-flow presets such
            as Generic TPU 95A HF have their own higher limits.
          </p>
        )}
      </div>
    </section>
  );
}
