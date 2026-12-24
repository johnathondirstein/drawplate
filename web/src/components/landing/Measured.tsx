import { useEffect, useRef, useState } from 'react';
import { ACCURACY } from '../../data/accuracy';
import type { ComparisonTabId } from '../../data/empiricalProof';
import { PRINT_RUNS, SPEED, SWAPS } from '../../data/measured';
import { HeroProofCompare } from '../hybrid/HeroProofCompare';
import { ProofRowList } from '../hybrid/ProofRowList';
import { developers, watch } from '../Navigation';

const total = (key: 'telemetryRows' | 'layersCompleted' | 'errors') =>
  PRINT_RUNS.reduce((sum, run) => sum + run[key], 0);

const NOTES = [
  [
    'Our test set',
    `We made ${ACCURACY.files} files with ${ACCURACY.slicerVersion} and set the answers before measuring. Drawplate was right on ${ACCURACY.pct} of those we counted, and caught all ${ACCURACY.mustFail} planted faults, of ${ACCURACY.defectKinds} kinds. Nobody else has repeated it.`,
  ],
  [
    'Two logged prints',
    `${total('layersCompleted')} layers and ${total('telemetryRows').toLocaleString('en-US')} log rows on one U1, with ${total('errors')} new head errors. The second stays incomplete, because a log cannot see if layers line up.`,
  ],
  [
    'The torn fit gauge',
    'The tower stood partly outside the probed area and layer 1 tore. We saw that ourselves, and no log of it was kept. The next try moved the tower, widened the first lines and ran hotter, so we cannot say which one helped. Nobody has printed a copy that Drawplate moved.',
  ],
  [
    'The probed area',
    'Taken as the box around the parts in the file. Whether the printer probes every corner of it is not measured.',
  ],
  [
    'The failing demo',
    'Drawplate wrote this file to trip the flow check. It is not a slicer export. The fixed copy keeps one note: look at the prime tower in Orca’s preview before you print.',
  ],
  [
    'The head swaps',
    `${SWAPS.beforeSwaps} and ${SWAPS.afterSwaps} are Orca’s own counts for one project, before and after its plates were split. The plate in the photo had ${SWAPS.strayOrangePlateSwaps} of the extra swaps. The sliced files are not in our repository. Drawplate adds a note about such a head, and the file can still pass.`,
  ],
  [
    'The two undersides',
    'One reported print, and its sliced file is not in our repository. We measured image contrast in this photo, not roughness or the force to pull supports off. The two bridges were printed with lines 90 degrees apart, which changes how light falls on them.',
  ],
  [
    'Speed',
    `A ${Math.round(SPEED.cliFileMb)} MB file took ${(SPEED.cliFileMb / SPEED.cliMbPerS).toFixed(2)} s and ${SPEED.cliPeakMemoryMb} MB of memory on our Mac with the command line tool.`,
  ],
  [
    'Privacy',
    'Browser checks stay in your tab; optional Orca pairing runs locally on this computer. Nothing is sent to control your U1.',
  ],
  [
    'What a pass means',
    'The file passed these checks. A dirty plate, wet filament or a clogged nozzle does not show in a file. What Drawplate cannot check, it never calls a pass.',
  ],
];

/** Everything the claims on this page rest on, in one place and in full. */
export function Measured() {
  const box = useRef<HTMLDetailsElement>(null);
  // A new object for every click, so the same row works twice in a row.
  const [asked, ask] = useState<{ id: ComparisonTabId }>();
  useEffect(() => {
    // Old links point at one photo inside here, and a closed section would hide it.
    const reveal = () => {
      const { hash } = location;
      if (hash && box.current && (hash === '#measured' || document.getElementById('measured')?.dataset.holds?.split(' ').includes(hash.slice(1))))
        box.current.open = true;
    };
    reveal();
    window.addEventListener('hashchange', reveal);
    return () => window.removeEventListener('hashchange', reveal);
  }, []);
  return (
    <section
      id="measured"
      className="wrap measured"
      aria-labelledby="measured-title"
      data-holds="clean-undersides first-layer-grip stray-swap-catch resume-shift-halt"
    >
      <h2 id="measured-title">How we measured this</h2>
      <p className="measured-lead">
        {ACCURACY.right} of {ACCURACY.counted} test files right. Another {ACCURACY.unsure} had no clear answer, so we
        left them out. The {ACCURACY.missed} it got wrong were good files that it failed.
      </p>
      <details ref={box}>
        <summary className="btn btn-raised">Show every number and its limits</summary>
        <dl className="measured-notes">
          {NOTES.map(([name, text]) => (
            <div key={name}>
              <dt>{name}</dt>
              <dd>{text}</dd>
            </div>
          ))}
        </dl>
        <HeroProofCompare asked={asked} />
        <ProofRowList show={(id) => ask({ id })} />
        <p className="measured-more">
          <a className="page-link" href={developers + '#accuracy'}>
            How it was measured
          </a>
          <a className="page-link" href={watch + '?view=peel'}>
            Measure the undersides yourself
          </a>
        </p>
      </details>
    </section>
  );
}
