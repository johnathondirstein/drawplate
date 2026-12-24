import { wholeFileProblem, type OrcaRecipe } from '../../lib/drawplate';
import { capText, fixRecipe, reviewCheck, type Check } from '../CheckMode';
import { Copy } from '../Inspector';
import { FlowReadout } from './ScarReadout';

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
  // The number for a flow problem already stands beside the steps, large and ready to copy.
  const shown = flow && selected ? fixRecipe(selected, report) : undefined;
  return (
    <section className="idea" aria-labelledby="orca-title">
      <h2 id="orca-title">What to change in Snapmaker Orca</h2>
      <p className="lead">Fix it at the source, so Print Plate works as usual.</p>
      <div className="orca-fix">
        <FlowReadout check={check} />
        <div className="stack">
        {recipes.length ? (
          recipes.map((recipe, i) => (
            <Recipe
              key={[recipe.start, recipe.breadcrumb, recipe.setting].join('|')}
              recipe={recipe}
              value={!sameSetting(shown, recipe)}
              last={i === recipes.length - 1}
            />
          ))
        ) : (
          <p>
            Check your nozzle and filament settings in Snapmaker Orca, slice again, then drop the new
            file here.
          </p>
        )}
        {shown?.copyValue && !whole && (
          <p className="small muted">
            {shown.copyValue} is 5% under the {capText(flow?.cap ?? 0)} cap, for margin.
          </p>
        )}
        </div>
      </div>
    </section>
  );
}
