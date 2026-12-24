import { BED_MM } from '../lib/drawplate';
import { along, between, type Camera, type Vec } from './gl';
import { BENCH, GRIP, LIP, point, TAN } from './studio';
import { isTravel, nozzleSpot, paint, tones, width } from './toolpath';
import type { PlateOverlay, View } from './ToolpathViewport';

/** Above this many moves on the plate, each one gets a single stroke instead of a shaded one. */
const MANY = 30000;

/**
 * The plate for a browser without WebGL 2, on a plain 2D canvas and through the same camera. The view
 * is always from above, so drawing the layers from the bottom up puts the right one in front.
 */
export function sketch(
  canvas: HTMLCanvasElement,
  { view: m, eye }: Camera,
  { view: v, dark, overlay, since }: { view: View; dark: boolean; overlay?: PlateOverlay; since: number },
) {
  const c = canvas.getContext('2d');
  if (!c || !canvas.width) return;
  const w = canvas.clientWidth || 1,
    h = canvas.clientHeight || 1,
    sharp = canvas.width / w;
  const depth = ([x, y, z]: Vec) => m[3] * x + m[7] * y + m[11] * z + m[15];
  /** Where a spot lands on the canvas. */
  const at = (p: Vec): [number, number] => {
    const [x, y, z] = p,
      d = depth(p);
    return [
      ((m[0] * x + m[4] * y + m[8] * z + m[12]) / d + 1) * (w / 2),
      (1 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / d) * (h / 2),
    ];
  };
  /** How many pixels a millimeter is there. */
  const size = (p: Vec) => h / (2 * TAN * depth(p));
  /** The part of an outline in front of the camera. Up close, some of the plate is behind it. */
  const ahead = (points: readonly Vec[], closed: boolean) => {
    const out: Vec[] = [];
    points.forEach((p, i) => {
      const last = i || closed ? points.at(i - 1)! : p;
      const now = depth(p) - 1,
        before = depth(last) - 1;
      if (now < 0 !== before < 0) {
        const t = before / (before - now);
        out.push(along(last, [p[0] - last[0], p[1] - last[1], p[2] - last[2]], t));
      }
      if (now >= 0) out.push(p);
    });
    return out;
  };
  const stretch = (a: Vec, b: Vec) => {
    const [from, to] = ahead([a, b], false);
    if (!to) return;
    c.moveTo(...at(from));
    c.lineTo(...at(to));
  };
  const trace = (points: readonly Vec[], closed = true) => {
    c.beginPath();
    ahead(points, closed).forEach((p, i) => (i ? c.lineTo(...at(p)) : c.moveTo(...at(p))));
    if (closed) c.closePath();
  };
  const area = (points: readonly Vec[], color: string) => {
    trace(points);
    c.fillStyle = color;
    c.fill();
  };
  const square = (out: number, y: number): Vec[] => [
    [-out, y, out], [BED_MM + out, y, out], [BED_MM + out, y, -BED_MM - out], [-out, y, -BED_MM - out],
  ];

  c.setTransform(sharp, 0, 0, sharp, 0, 0);
  c.clearRect(0, 0, w, h);
  c.lineCap = c.lineJoin = 'round';
  c.globalAlpha = 1;

  /* The plate: its frame with the sides that face the camera, the sheet, and its markings */

  const { base, line } = dark ? BENCH.chamber : BENCH.light;
  const metal = dark ? '#7C879A' : '#C5CDD9';
  const top = square(5, -2),
    foot = square(5, -10);
  c.shadowColor = dark ? 'rgb(0 0 0 / 55%)' : 'rgb(10 18 36 / 26%)';
  c.shadowBlur = 44 * sharp;
  c.shadowOffsetY = 12 * sharp;
  area(foot, metal);
  c.shadowColor = 'transparent';
  const shades = [0.12, 0.38, 0.5, 0.3];
  top.forEach((a, i) => {
    const b = top[(i + 1) % 4];
    // Outward is to the right of the way around.
    const facing = (b[2] - a[2]) * (a[0] - eye[0]) - (b[0] - a[0]) * (a[2] - eye[2]);
    if (facing > 0) area([a, b, foot[(i + 1) % 4], foot[i]], between(metal, '#1B2230', shades[i]));
  });
  area(top, metal);
  area(square(2.5, -0.1), dark ? '#465063' : '#566071');
  area(LIP.map(([x, y]) => point(x, y, 0)), base);
  area(square(0, 0), base);
  c.strokeStyle = line;
  for (const [step, alpha] of [[10, dark ? 0.1 : 0.12], [50, dark ? 0.16 : 0.2]] as const) {
    c.globalAlpha = alpha;
    c.lineWidth = 1;
    c.beginPath();
    for (let mm = 0; mm <= BED_MM; mm += step)
      for (const [a, b] of [[point(mm, 0, 0), point(mm, BED_MM, 0)], [point(0, mm, 0), point(BED_MM, mm, 0)]]) stretch(a, b);
    c.stroke();
  }
  if (overlay) {
    const { image, minX, minY, maxX, maxY } = overlay;
    c.globalAlpha = 1;
    // In small squares, because a 2D canvas can slant a picture but not make its far side smaller.
    const n = 12,
      [iw, ih] = [image.width / n, image.height / n];
    const spot = (i: number, j: number) => point(minX + ((maxX - minX) * i) / n, maxY - ((maxY - minY) * j) / n, 0);
    for (let j = 0; j < n; j++)
      for (let i = 0; i < n; i++) {
        const corners = [spot(i, j), spot(i + 1, j), spot(i, j + 1)];
        if (corners.some((p) => depth(p) < 1)) continue;
        const [o, x, y] = corners.map(at);
        c.setTransform(
          (sharp * (x[0] - o[0])) / iw, (sharp * (x[1] - o[1])) / iw,
          (sharp * (y[0] - o[0])) / ih, (sharp * (y[1] - o[1])) / ih, sharp * o[0], sharp * o[1],
        );
        c.drawImage(image, i * iw, j * ih, iw, ih, 0, 0, iw * 1.01, ih * 1.01);
      }
    c.setTransform(sharp, 0, 0, sharp, 0, 0);
  }
  c.globalAlpha = 0.5;
  c.lineWidth = 1.5;
  c.setLineDash([5, 4]);
  trace([[GRIP.minX, GRIP.minY], [GRIP.maxX, GRIP.minY], [GRIP.maxX, GRIP.maxY], [GRIP.minX, GRIP.maxY]].map(([x, y]) => point(x, y, 0)));
  c.stroke();
  c.setLineDash([]);

  /* The moves */

  c.globalAlpha = 1;
  const { ink, edge, fault } = tones(dark);
  if (v.data?.meta.layerZMm.length) {
    const { segments: a, meta } = v.data,
      { layerZMm, layerSegmentOffsets: offsets } = meta;
    const first = v.all ? 0 : v.layer - 1;
    const many = (offsets[v.layer] ?? 0) - (offsets[first] ?? 0) > MANY;
    const darker = new Map<string, string>();
    const under = (color: string) => {
      let shade = darker.get(color);
      if (!shade) darker.set(color, (shade = between(color, '#0A0D12', 0.5)));
      return shade;
    };
    /** One layer in one go: moves that follow each other with the same look share a stroke. */
    const strokes = (l: number, lift: number, thick: number, tint: (color: string) => string) => {
      let look = '';
      for (let i = (offsets[l] ?? 0) * 7; i < (offsets[l + 1] ?? 0) * 7; i += 7) {
        if (isTravel(a, i)) continue;
        const from = point(a[i], a[i + 1], layerZMm[l] + lift);
        const color = tint(paint(a, i, v.color, dark));
        const wide = Math.max(0.6, Math.round(width(v.data!, i) * size(from) * thick * 4) / 4);
        if (look !== color + wide) {
          if (look) c.stroke();
          look = color + wide;
          c.strokeStyle = color;
          c.lineWidth = wide;
          c.beginPath();
        }
        stretch(from, point(a[i + 2], a[i + 3], layerZMm[l] + lift));
      }
      if (look) c.stroke();
    };
    for (let l = first; l < v.layer; l++) {
      if (!many) strokes(l, -0.1, 1, under);
      strokes(l, 0.1, many ? 1 : 0.7, (color) => color);
    }
    const nozzle = nozzleSpot(v, since);
    if (nozzle) {
      const [x, y] = at(nozzle);
      c.fillStyle = ink;
      c.strokeStyle = edge;
      c.lineWidth = 2;
      c.beginPath();
      c.arc(x, y, 5, 0, 2 * Math.PI);
      c.fill();
      c.stroke();
    }
  }
  if (v.marker) {
    const spot = point(v.marker.xMm, v.marker.yMm, v.marker.zMm);
    // As large as the pin in 3D: smaller up close, where it would cover what it points at.
    const mm = v.focus ? 0.7 : 1.5;
    const ring = Array.from({ length: 32 }, (_, i): Vec => {
      const t = (i * Math.PI) / 16;
      return [spot[0] + 6 * mm * Math.cos(t), spot[1], spot[2] + 6 * mm * Math.sin(t)];
    });
    const head = along(spot, [0, 1, 0], 18 * mm),
      px = size(spot) * mm;
    for (const [tint, more] of [[edge, 1.5], [fault, 0]] as const) {
      c.strokeStyle = c.fillStyle = tint;
      c.lineWidth = Math.max(1.5, px * 1.1) + more * 2;
      trace(ring);
      c.stroke();
      trace([spot, head], false);
      c.stroke();
      c.beginPath();
      c.arc(...at(head), Math.max(4, px * 2.4) + more, 0, 2 * Math.PI);
      c.fill();
    }
  }
}
