import { useEffect, useMemo, useState } from 'react';
import type { GcodePreviewPayload } from '../../lib/drawplate';
import { detailPaths, type Contact, type SupportReview } from '../../lib/support';
import './support.css';

const tab = (c: Contact) => c.roof ? 'Under the bridge' : 'Support base';
const material = (c: Contact, model: boolean) => model ? c.model : c.support;
const mm = (x: number) => Number(x.toFixed(3));
const at1 = (x: number) => x.toFixed(1);

/** The line style of one path in the drawing, so the two are told apart without color. */
function Key({ model }: { model: boolean }) {
  return (
    <svg className="path-key" data-side={model ? 'model' : 'support'} width="28" height="8" aria-hidden="true">
      <path d="M2 4H26" />
    </svg>
  );
}

/** A pair of XY projections. Separation is for reading, never a measurement of the air gap. */
function Layers({ data, spot, plate }: { data: GcodePreviewPayload; spot: Contact; plate: (n?: number) => void }) {
  const [together, overlay] = useState(false);
  const { at, roof } = spot;
  const paths = useMemo(() => ({
    model: detailPaths(data, spot, true),
    support: detailPaths(data, spot, false),
  }), [data, spot]);
  function sheet(model: boolean) {
    const draw = model ? paths.model : paths.support;
    return (
      <g className={model === roof ? 'upper' : 'lower'} data-side={model ? 'model' : 'support'}>
        <path className="sheet" d="M-192 0L0 -72L192 0L0 72Z" />
        <path className="nearby" d={draw.nearby} />
        <path className="crossing" d={draw.focus} />
        <circle r="9" />
      </g>
    );
  }
  function label(model: boolean) {
    const layer = model ? at.modelLayer : at.supportLayer;
    const head = model ? at.modelHead : at.supportHead;
    return (
      <div className="path-label">
        <strong>
          <Key model={model} />
          {material(spot, model)} {model ? (roof ? 'bridge' : 'surface') : spot.body ? 'support' : 'interface'}
        </strong>
        <span>Head {head}, layer {layer}</span>
        <button type="button" className="btn btn-quiet" onClick={() => plate(layer)}>Show layer {layer}</button>
      </div>
    );
  }
  return (
    <figure className="support-figure" data-joined={together || undefined}>
      <svg viewBox="-203 -166 406 332" role="img" aria-label={`${spot.title}. The two dots mark the same spot on the plate.`}>
        {sheet(!roof)}
        <path className="connector" d="M0 -76V76" />
        {sheet(roof)}
      </svg>
      <figcaption>
        {label(roof)}
        <button type="button" className="btn btn-quiet" aria-pressed={together} onClick={() => overlay(!together)}>
          Overlay layers
        </button>
        {label(!roof)}
      </figcaption>
      <p className="support-scope">
        Both lines cross at X {at1(at.xyMm[0])}, Y {at1(at.xyMm[1])} mm, seen from above.
        {!together && ' The layers are drawn apart so you can see them. The space between them is not the air gap.'}
        {(paths.model.sampled || paths.support.sampled) && ' Some nearby paths are hidden.'}
      </p>
    </figure>
  );
}

export function MaterialUse({ review }: { review: SupportReview }) {
  return (
    <div className="support-block">
      <h3>Where each plastic prints</h3>
      <dl className="material-use">
        {review.uses.map(({ head, material, roles, layers }) => (
          <div key={head}>
            <dt>{material} on Head {head}</dt>
            <dd>
              {roles.join(', ')}
              {!!layers.length && (
                <span>Interface on {layers.length === 1 && !layers[0].includes('–') ? 'layer' : 'layers'} {layers.join(', ')}{review.evidence.rangesIncomplete && ' (partial list)'}</span>
              )}
            </dd>
          </div>
        ))}
        {review.unnamed.map((head) => (
          <div key={head}>
            <dt>Head {head}</dt>
            <dd>prints supports, but the file does not name its plastic</dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

/** A file with support or tower plastic but no matched crossing still says where each plastic goes. */
function NoSpot({ review }: { review: SupportReview }) {
  const e = review.evidence;
  return (
    <div className="support-summary">
      <h2>No contact spot found</h2>
      <p>
        Drawplate matched no support line with a bridge or top surface, so it cannot say which plastic touches
        an underside.{e.searchLimited && ' Only some paths could be checked, so one may still be there.'}
      </p>
      {e.topLayers === 0 && !e.settingsConflict && review.uses.some((u) => u.roles.some((r) => r.startsWith('support'))) && (
        <p>Top interface layers is 0 in this file, so it asks for no interface under bridges.</p>
      )}
    </div>
  );
}

function Limits({ review }: { review: SupportReview }) {
  return (
    <div className="support-block">
      <h3>What this file cannot show</h3>
      <ul className="support-limits">
        {review.spots.length > 0 && (
          <li>One crossing shows one spot. The rest of the roof and other supports can differ.</li>
        )}
        <li>Whether the support will come off cleanly, or how the surface will look. Print a small test first.</li>
        <li>Which spools are loaded on your printer.</li>
        {review.spots.length > 0 && !review.spots.some((s) => s.roof && !s.body) && (
          <li>Any support interface under a bridge. None was matched.</li>
        )}
        {review.evidence.searchLimited && <li>Every path. Only some could be checked.</li>}
      </ul>
    </div>
  );
}

function Details({ spot, review }: { spot: Contact; review: SupportReview }) {
  const { at, roof } = spot;
  const e = review.evidence;
  const spacing = roof ? e.topSpacingMm : e.bottomSpacingMm;
  const count = roof ? e.topLayers : e.bottomLayers;
  const row = (model: boolean) => (
    <li>
      {material(spot, model)} on Head {model ? at.modelHead : at.supportHead}, layer {model ? at.modelLayer : at.supportLayer},
      {' '}Z {mm(model ? at.modelZMm : at.supportZMm)} mm, line {model ? at.modelLine : at.supportLine}
    </li>
  );
  return (
    <details className="support-details">
      <summary>Show exact lines</summary>
      <p>The lines cross at X {mm(at.xyMm[0])}, Y {mm(at.xyMm[1])} mm.</p>
      <ul>{row(roof)}{row(!roof)}</ul>
      {!e.settingsConflict && (count != null || spacing != null) && (
        <p>
          {count != null && `${roof ? 'Top' : 'Bottom'} interface layers: ${count < 0 ? 'same as top' : count}. `}
          {spacing != null && `${roof ? 'Top' : 'Bottom'} interface spacing: ${mm(spacing)} mm.`}
        </p>
      )}
    </details>
  );
}

/** A path in one spot is evidence about that spot. No inference about adhesion or unseen areas. */
export function SupportDetail({ data, review, plate }: {
  data: GcodePreviewPayload;
  review: SupportReview;
  /** Back to the full plate, at a layer when one is named. */
  plate: (n?: number) => void;
}) {
  const [index, select] = useState(0);
  const spot = review.spots[index] ?? review.spots[0];
  const { spots } = review;
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented && !document.querySelector('dialog[open], .popover-card')) {
        e.preventDefault();
        plate();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [plate]);
  return (
    <section
      className="support-detail"
      aria-label="Where supports touch the part"
    >
      <div className="stage-bar">
        <div className="support-locations" role="group" aria-label="Contact spots">
          {spots.map((item, i) => {
            const multiple = spots.some(other => other !== item && other.roof === item.roof);
            const text = multiple ? `${item.roof ? 'Bridge' : 'Base'} ${item.body ? 'support' : 'contact'}` : tab(item);
            return spots.length === 1 ? <strong key={i}>{text}</strong> : (
              <button type="button" className="btn btn-quiet" key={i} aria-pressed={item === spot} onClick={() => select(i)}>
                {text}
              </button>
            );
          })}
        </div>
        <button type="button" className="btn btn-quiet" autoFocus onClick={() => plate()}>Back to plate</button>
      </div>
      <div className="support-body">
        {spot ? (
          <>
            <div className="support-summary" aria-live="polite">
              <h2>{spot.title}</h2>
              <p>{spot.note}</p>
            </div>
            <Layers data={data} spot={spot} plate={plate} />
          </>
        ) : (
          <NoSpot review={review} />
        )}
        {spot?.fix && (
          <div className="support-fix">
            <h3>What to change in Snapmaker Orca</h3>
            <p>{spot.fix}</p>
          </div>
        )}
        <MaterialUse review={review} />
        <Limits review={review} />
        {spot && <Details key={index} spot={spot} review={review} />}
      </div>
    </section>
  );
}
