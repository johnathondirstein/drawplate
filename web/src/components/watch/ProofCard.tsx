import { U1Activity } from '../U1Activity';
import { useEffect, useRef, useState } from 'react';
import { compareRelief, type RgbaImage } from '../../lib/peel';
import {
  SECTION_WORDS,
  verifyPrintReceipt,
  type ReceiptCheck,
  type SectionState,
} from '../../lib/printReceipt';
import type { PeelAnalysisResult, PeelResidueMetrics, PrintReceiptV1 } from '../../lib/watch';
import { download, StateIcon } from '../Inspector';

/* Words shared by the page, the card and the printed sheet */

/** The answer in one line. It says how the photos look, because that is all that was measured. */
export function peelVerdict(peel: Pick<PeelAnalysisResult, 'a' | 'b'>): string {
  const { ratio, clear, rougher } = compareRelief(peel.a.relief, peel.b.relief);
  if (!clear) return 'No clear difference';
  const [rough, smooth] = rougher === 'a' ? ['A', 'B'] : ['B', 'A'];
  return `${rough} shows ${ratio.toFixed(1)} times the image texture of ${smooth}`;
}

export function residueWords(residue: PeelResidueMetrics | null): string {
  if (!residue) return 'Release color not measured';
  if (!residue.specks) return 'No release filament found on B';
  return `${residue.specks} ${residue.specks === 1 ? 'speck' : 'specks'} of release filament on B, ${residue.areaMm2.toFixed(2)} mm²`;
}

const isMadeUp = (peel: PeelAnalysisResult) => peel.origin === 'simulated';

/* Pictures in and out of a receipt */

function pngBlob(base64: string) {
  const bytes = Uint8Array.from(atob(base64), (char) => char.charCodeAt(0));
  return new Blob([bytes.slice()], { type: 'image/png' });
}

/** The exact pixels of a saved crop. Color profiles are left out, or the numbers would shift. */
export async function decodeCrop(base64: string): Promise<RgbaImage | null> {
  let picture: ImageBitmap | undefined;
  try {
    picture = await createImageBitmap(pngBlob(base64), { colorSpaceConversion: 'none' });
    const canvas = document.createElement('canvas');
    canvas.width = picture.width;
    canvas.height = picture.height;
    const c = canvas.getContext('2d', { willReadFrequently: true });
    if (!c) return null;
    c.drawImage(picture, 0, 0);
    return c.getImageData(0, 0, canvas.width, canvas.height);
  } catch {
    return null;
  } finally {
    picture?.close();
  }
}

/* The card */

const WIDTH = 1200,
  HEIGHT = 630;
/** The light theme's own colors. A saved picture has no dark theme. */
const INK = '#12161b',
  MUTED = '#525d69';
const font = (weight: number, size: number) => `${weight} ${size}px 'Mona Sans', system-ui, sans-serif`;

async function drawCard(peel: PeelAnalysisResult, selfSha256: string): Promise<Blob> {
  // A canvas does not wait for web fonts by itself.
  await Promise.all([500, 620].map((weight) => document.fonts.load(font(weight, 24))));
  const canvas = document.createElement('canvas');
  canvas.width = WIDTH;
  canvas.height = HEIGHT;
  const c = canvas.getContext('2d');
  if (!c) throw new Error('No canvas');
  c.fillStyle = '#f3f5f8';
  c.fillRect(0, 0, WIDTH, HEIGHT);

  c.fillStyle = INK;
  c.font = font(620, 44);
  c.fillText(peelVerdict(peel), 40, 70);
  c.fillStyle = MUTED;
  c.font = font(500, 22);
  c.fillText(residueWords(peel.residue), 40, 106);

  for (const [i, side] of [peel.a, peel.b].entries()) {
    const x = 40 + i * 570,
      y = 132,
      w = 550,
      h = 412;
    const picture = await createImageBitmap(pngBlob(side.cropPngBase64));
    try {
      c.imageSmoothingQuality = 'high';
      c.drawImage(picture, x, y, w, h);
    } finally {
      picture.close();
    }
    if (isMadeUp(peel)) {
      c.font = font(620, 24);
      const words = 'Demo';
      const wide = c.measureText(words).width + 32;
      c.fillStyle = INK;
      c.fillRect(x, y, wide, 44);
      c.fillStyle = '#ffffff';
      c.fillText(words, x + 16, y + 30);
    }
    c.fillStyle = INK;
    c.font = font(620, 22);
    c.fillText(i ? 'B' : 'A', x, y + h + 32);
    c.fillStyle = MUTED;
    c.font = font(500, 22);
    c.fillText(`Relief ${side.relief.toFixed(1)}%`, x + 28, y + h + 32);
  }

  c.fillStyle = MUTED;
  c.font = font(500, 18);
  c.fillText(
    isMadeUp(peel)
      ? 'Simulated surfaces from the Undersides sample, not photos of a print.'
      : 'Measured from photos with Drawplate for Snapmaker U1.',
    40,
    612,
  );
  c.textAlign = 'right';
  c.fillText('Receipt ' + selfSha256.slice(0, 12), WIDTH - 40, 612);
  return new Promise((resolve, reject) =>
    canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error('No PNG'))), 'image/png'),
  );
}

/** Save the result as a picture, as a receipt, or on paper. */
export function ProofCard({ receipt }: { receipt: PrintReceiptV1 }) {
  const [failed, fail] = useState(false);
  const { peel } = receipt;
  if (!peel) return null;
  const madeUp = isMadeUp(peel);
  const name = madeUp ? 'peel-example' : 'peel';
  async function savePicture(from: PeelAnalysisResult) {
    try {
      download(await drawCard(from, receipt.selfSha256), name + '-proof-card.png');
      fail(false);
    } catch {
      fail(true);
    }
  }
  return (
    <div className="proof-card">
      <div className="actions">
        <button type="button" className="btn btn-raised" onClick={() => void savePicture(peel)}>
          Save as image
        </button>
        <button
          type="button"
          className="btn btn-raised"
          onClick={() =>
            download(
              new Blob([JSON.stringify(receipt, null, 2)], { type: 'application/json' }),
              name + '-receipt.json',
            )
          }
        >
          Save receipt
        </button>
        <button type="button" className="btn btn-raised" onClick={() => window.print()}>
          Print on paper
        </button>
      </div>
      {failed && (
        <p className="small" role="alert">
          This browser could not save the picture.
        </p>
      )}
      {peel.origin === 'u1-bed' && (
        <p className="small muted">
          The run audit does not accept a picture from the U1 camera as proof of the underside. For
          that, photograph the underside yourself and save a receipt from those photos.
        </p>
      )}
      {/* Only on paper. The rest of the page stays off it. */}
      <section className="proof-print">
        <h2>{peelVerdict(peel)}</h2>
        <p>{residueWords(peel.residue)}</p>
        {madeUp && <p>Demo. These are simulated surfaces, not photos of a print.</p>}
        <div className="proof-pair">
          {[peel.a, peel.b].map((side, i) => (
            <figure key={i}>
              <img
                src={'data:image/png;base64,' + side.cropPngBase64}
                alt={`Underside ${i ? 'B' : 'A'}`}
              />
              <figcaption>
                {i ? 'B' : 'A'}, relief {side.relief.toFixed(1)}%, edges {side.edges.toFixed(1)}%,
                patchiness {side.patchiness.toFixed(1)}%
              </figcaption>
            </figure>
          ))}
        </div>
        <p className="mono">{receipt.selfSha256}</p>
      </section>
    </div>
  );
}

/* Checking a receipt somebody sent */

const TONES: Record<SectionState, 'pass' | 'fail' | undefined> = {
  recomputed: 'pass',
  hash: 'pass',
  reported: undefined,
  mismatch: 'fail',
  empty: undefined,
};

/** Takes a receipt from the button here or from a drop anywhere on the page. */
export function ReceiptVerifier({ file, choose }: { file?: File; choose: (file: File) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const [check, set] = useState<{ file: File; result: ReceiptCheck }>();
  useEffect(() => {
    if (!file) return;
    let stale = false;
    file
      .text()
      .then((text) => JSON.parse(text) as unknown)
      .catch(() => null)
      .then((data) => verifyPrintReceipt(data, decodeCrop))
      .then((result) => {
        if (!stale) set({ file, result });
      });
    return () => {
      stale = true;
    };
  }, [file]);
  const result = check?.file === file ? check?.result : undefined;
  return (
    <div className="verifier stack">
      <div className="verifier-head">
        <p>Got a receipt from someone? Drop the .json file here, or choose it.</p>
        <button type="button" className="btn btn-raised" onClick={() => input.current?.click()}>
          Check a receipt
        </button>
        <input
          type="file"
          hidden
          ref={input}
          accept=".json,application/json"
          aria-label="Choose a receipt"
          onChange={(e) => {
            const next = e.target.files?.[0];
            if (next) choose(next);
            e.target.value = '';
          }}
        />
      </div>
      <div aria-live="polite">
        {file && !result && <U1Activity compact label={`Checking ${file.name}`} />}
        {result?.problem && (
          <p className="verifier-answer">
            <StateIcon tone="warn" size={20} />
            <strong>{result.problem}</strong>
          </p>
        )}
        {result && !result.problem && (
          <>
            <p className="verifier-answer">
              <StateIcon tone={result.ok ? 'pass' : 'fail'} size={20} />
              <strong>
                {result.ok ? 'This receipt is unchanged' : 'This receipt does not add up'}
              </strong>
            </p>
            <dl className="verifier-rows">
              {result.sections.map(({ name, state, detail }) => (
                <div key={name}>
                  <dt>{name}</dt>
                  <dd>
                    <strong
                      className={
                        TONES[state] === 'pass' ? 'safe' : TONES[state] === 'fail' ? 'fault' : ''
                      }
                    >
                      {SECTION_WORDS[state]}
                    </strong>
                    <span className="small muted">{detail}</span>
                  </dd>
                </div>
              ))}
            </dl>
          </>
        )}
      </div>
    </div>
  );
}
