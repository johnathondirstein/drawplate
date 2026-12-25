import { useState } from 'react';
import { SCAR_BED, SCAR_MODEL, SCAR_RELEASE, type ProjectMesh } from '../../lib/drawplate';
import { onFirstPlate } from '../../lib/bedTopography';
import { siteAddress } from '../../lib/siteAddress';
import { stem } from '../../lib/sources';
import { download } from '../Inspector';
import { areaText } from '../ProjectMode';
import type { Card } from './shareCard';

type Box = { x: number; y: number; w: number; h: number };

const WIDTH = 1200,
  HEIGHT = 630;
/** The light theme's own colors, see index.css. A saved picture has no dark theme. */
const INK = '#161716',
  MUTED = '#565853',
  LINE = '#D3D3CF';
const SANS = "'Mona Sans', system-ui, sans-serif";
const font = (weight: number, size: number) => `${weight} ${size}px ${SANS}`;

function rounded(c: CanvasRenderingContext2D, { x, y, w, h }: Box, r: number, fill: string) {
  c.beginPath();
  c.roundRect(x, y, w, h, r);
  c.fillStyle = fill;
  c.fill();
}

/** Cuts text that would run past `width`. */
function clip(c: CanvasRenderingContext2D, text: string, width: number) {
  if (c.measureText(text).width <= width) return text;
  let end = text.length;
  while (end > 1 && c.measureText(text.slice(0, end) + '...').width > width) end--;
  return text.slice(0, end) + '...';
}

/** The word that says whether a panel is drawn from the model or photographed. */
function stamp(c: CanvasRenderingContext2D, word: 'Preview' | 'Printed', panel: Box) {
  c.font = font(700, 20);
  const w = c.measureText(word).width + 28;
  const box = { x: panel.x + panel.w - w - 16, y: panel.y + 16, w, h: 36 };
  rounded(c, box, 6, word === 'Printed' ? '#0B6B30' : INK);
  c.fillStyle = '#FFFFFF';
  c.fillText(word, box.x + 14, box.y + 25);
}

/**
 * The model seen straight from below, with no perspective. Right is +X and the front edge is at
 * the top, which is how the part looks when it is tipped over toward you.
 */
function underside(
  c: CanvasRenderingContext2D,
  { positions: p, heads, scarClasses }: ProjectMesh,
  box: Box,
  bedColor: string,
) {
  const faces: { t: number; depth: number; kind: number }[] = [];
  let minX = Infinity,
    maxX = -Infinity,
    minY = Infinity,
    maxY = -Infinity;
  for (let t = 0; t < heads.length; t++) {
    const i = t * 9;
    // Only the first plate, the same as the 3D view.
    if (!onFirstPlate(p, i)) continue;
    for (let v = i; v < i + 9; v += 3) {
      minX = Math.min(minX, p[v]);
      maxX = Math.max(maxX, p[v]);
      minY = Math.min(minY, p[v + 1]);
      maxY = Math.max(maxY, p[v + 1]);
    }
    // Faces that look down are the ones seen from below.
    const down =
      (p[i + 3] - p[i]) * (p[i + 7] - p[i + 1]) - (p[i + 4] - p[i + 1]) * (p[i + 6] - p[i]) < 0;
    if (down)
      faces.push({
        t,
        depth: (p[i + 2] + p[i + 5] + p[i + 8]) / 3,
        kind: scarClasses?.[t] ?? 0,
      });
  }
  if (!faces.length) return;
  // Farthest first. The model-landing class goes last, so a lower deck never hides it.
  faces.sort((a, b) => Number(a.kind === 2) - Number(b.kind === 2) || b.depth - a.depth);
  const scale = Math.min(box.w / (maxX - minX || 1), box.h / (maxY - minY || 1));
  const left = box.x + (box.w - (maxX - minX) * scale) / 2,
    top = box.y + (box.h - (maxY - minY) * scale) / 2;
  const at = (v: number) =>
    [left + (p[v] - minX) * scale, top + (p[v + 1] - minY) * scale] as const;
  const highest = faces.reduce((z, f) => Math.max(z, f.depth), 1);

  // Edges where the class or height changes. Very dense meshes skip them.
  const edges = faces.length < 30000 ? new Map<string, { a: number; b: number; key: string }>() : null;
  const outline = new Set<string>();
  c.lineJoin = 'round';
  for (const { t, depth, kind } of faces) {
    const corners = [t * 9, t * 9 + 3, t * 9 + 6];
    // Higher faces are drawn darker, so the depth of the shape still shows.
    const tone = Math.round(206 - 62 * Math.max(0, depth / highest));
    const color =
      kind === 1 ? bedColor : kind === 2 ? SCAR_MODEL : `rgb(${tone + 7} ${tone + 8} ${tone + 4})`;
    c.beginPath();
    corners.forEach((v, n) => (n ? c.lineTo(...at(v)) : c.moveTo(...at(v))));
    c.closePath();
    c.fillStyle = color;
    c.fill();
    // A hairline in the same color closes the seam between two triangles.
    c.strokeStyle = color;
    c.lineWidth = 0.75;
    c.stroke();
    if (!edges) continue;
    for (let n = 0; n < 3; n++) {
      const a = corners[n],
        b = corners[(n + 1) % 3];
      const ends = [a, b].map((v) => `${p[v]},${p[v + 1]},${p[v + 2]}`).sort();
      const id = ends.join('|'),
        key = `${kind}:${depth.toFixed(2)}`;
      const seen = edges.get(id);
      if (!seen) edges.set(id, { a, b, key });
      else if (seen.key === key) outline.add(id);
    }
  }
  if (!edges) return;
  c.beginPath();
  for (const [id, { a, b }] of edges) {
    if (outline.has(id)) continue;
    c.moveTo(...at(a));
    c.lineTo(...at(b));
  }
  c.strokeStyle = 'rgb(22 23 22 / 55%)';
  c.lineWidth = 1.5;
  c.stroke();
}

/** Fills the panel with the photo, cropping the longer side. */
function cover(c: CanvasRenderingContext2D, photo: ImageBitmap, box: Box) {
  const scale = Math.max(box.w / photo.width, box.h / photo.height);
  const w = box.w / scale,
    h = box.h / scale;
  c.save();
  c.beginPath();
  c.roundRect(box.x, box.y, box.w, box.h, 8);
  c.clip();
  c.drawImage(photo, (photo.width - w) / 2, (photo.height - h) / 2, w, h, box.x, box.y, box.w, box.h);
  c.restore();
}

async function draw(card: Card, photo?: ImageBitmap): Promise<Blob> {
  const { name, mesh, scarMap, release, nozzleMm, heads, otherChanges } = card;
  // A canvas does not wait for web fonts by itself.
  await Promise.all([500, 650, 800].map((weight) => document.fonts.load(font(weight, 24))));
  const canvas = document.createElement('canvas');
  canvas.width = WIDTH;
  canvas.height = HEIGHT;
  const c = canvas.getContext('2d');
  if (!c) throw new Error('No canvas');
  c.fillStyle = '#F1F1EF';
  c.fillRect(0, 0, WIDTH, HEIGHT);

  c.fillStyle = INK;
  c.font = font(800, 38);
  c.fillText(clip(c, stem(name), 1120), 40, 62);
  c.fillStyle = MUTED;
  c.font = font(500, 22);
  const zones = [
    scarMap.bedAreaCm2 > 0 && `${areaText(scarMap.bedAreaCm2)} over the bed`,
    scarMap.modelAreaCm2 > 0 && `${areaText(scarMap.modelAreaCm2)} above the model`,
  ].filter(Boolean);
  c.fillText(
    `Overhang that needs support: ${zones.join(', ')}. ${nozzleMm} mm nozzle.`,
    40,
    100,
  );

  const before = { x: 40, y: 124, w: 550, h: 358 },
    after = { x: 610, y: 124, w: 550, h: 358 };
  for (const panel of [before, after]) rounded(c, panel, 8, '#FFFFFF');
  const art = (panel: Box) => ({ x: panel.x + 32, y: panel.y + 72, w: panel.w - 64, h: 230 });
  const title = (text: string, panel: Box) => {
    c.fillStyle = INK;
    c.font = font(650, 24);
    c.fillText(text, panel.x + 24, panel.y + 42);
  };
  const caption = (text: string, panel: Box) => {
    c.fillStyle = MUTED;
    c.font = font(500, 20);
    c.fillText(clip(c, text, panel.w - 48), panel.x + 24, panel.y + panel.h - 22);
  };

  title('Before: normal supports', before);
  underside(c, mesh, art(before), SCAR_BED);
  caption(
    scarMap.modelAreaCm2 > 0
      ? 'From below. Red is over bed, pale red over model.'
      : 'Seen from below. Red needs support.',
    before,
  );
  stamp(c, 'Preview', before);

  if (photo) {
    cover(c, photo, after);
    rounded(c, { x: after.x + 16, y: after.y + 16, w: 220, h: 36 }, 6, '#FFFFFF');
    c.fillStyle = INK;
    c.font = font(650, 20);
    c.fillText('After: finished print', after.x + 30, after.y + 41);
    stamp(c, 'Printed', after);
  } else {
    title('After: planned release layer', after);
    underside(c, mesh, art(after), SCAR_RELEASE);
    caption(`Head ${release.head} (${release.material}) planned for the contact layers`, after);
    stamp(c, 'Preview', after);
  }

  heads.forEach(({ head, material, color }, i) => {
    const chip = { x: 40 + i * 285, y: 498, w: 265, h: 46 };
    rounded(c, chip, 6, '#FFFFFF');
    c.beginPath();
    c.arc(chip.x + 26, chip.y + 23, 11, 0, 2 * Math.PI);
    c.fillStyle = color;
    c.fill();
    c.strokeStyle = '#7C7D78';
    c.lineWidth = 1;
    c.stroke();
    c.fillStyle = INK;
    c.font = font(650, 20);
    c.fillText(`Head ${head}  ${material}`, chip.x + 48, chip.y + 30);
  });

  c.fillStyle = MUTED;
  c.font = font(500, 18);
  if (otherChanges.length)
    c.fillText(clip(c, `Also different after, among other settings: ${otherChanges.join(', ')}.`, 1120), 40, 574);
  c.fillStyle = LINE;
  c.fillRect(40, 590, 1120, 1);

  // The address keeps its room, and the words on the left give way.
  const site = siteAddress();
  let room = 1120;
  if (site) {
    c.font = font(650, 18);
    c.fillStyle = INK;
    const address = clip(c, site, 480);
    const wide = c.measureText(address).width;
    c.fillText(address, 1160 - wide, 616);
    room -= wide + 32;
  }
  c.font = font(500, 18);
  c.fillStyle = MUTED;
  c.fillText(clip(c, 'Flip it over. Prepared locally with Drawplate for Snapmaker U1', room), 40, 616);

  return new Promise((resolve, reject) =>
    canvas.toBlob((blob) => (blob ? resolve(blob) : reject(new Error('No PNG'))), 'image/png'),
  );
}

const fileName = (card: Card) => stem(card.name) + '-share-card.png';

/** Saves a before and after picture of this model, drawn here in the browser. */
export function ShareCardButton({ card }: { card: Card }) {
  const [failed, fail] = useState(false);
  async function save() {
    try {
      download(await draw(card), fileName(card));
      fail(false);
    } catch {
      fail(true);
    }
  }
  return (
    <button type="button" className="btn btn-quiet" onClick={save}>
      <span aria-live="polite">
        {failed ? 'Could not save the picture' : 'Save comparison image'}
      </span>
    </button>
  );
}

/** The same picture with a photo of the finished print as its second half, for later. */
export function PhotoCardLink({ card }: { card: Card }) {
  const [problem, setProblem] = useState('');
  async function make(file: File) {
    let bitmap: ImageBitmap | undefined;
    try {
      bitmap = await createImageBitmap(file);
      download(await draw(card, bitmap), fileName(card));
      setProblem('');
    } catch {
      setProblem('That photo could not be used. Try a JPG or PNG.');
    } finally {
      bitmap?.close();
    }
  }
  return (
    <div>
      <p className="small muted">Already printed it?</p>
      <label className="btn btn-quiet share-photo">
        Add print photo
        <input
          type="file"
          className="sr-only"
          accept="image/*"
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) void make(file);
            e.target.value = '';
          }}
        />
      </label>
      {problem && (
        <p className="small" role="alert">
          {problem}
        </p>
      )}
    </div>
  );
}
