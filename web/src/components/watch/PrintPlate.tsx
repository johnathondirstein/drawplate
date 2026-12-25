import { useEffect, useRef, useState } from 'react';
import { BED_MM, HEAD_COLORS } from '../../lib/basics';
import type { GcodePreviewPayload } from '../../lib/drawplate';
import { light, Solid, type Camera, type Item } from '../gl';
import { sketch } from '../sketch';
import { orbit, point, studio } from '../studio';
import { beads, isTravel, legible } from '../toolpath';
import type { Moment } from './moments';

/** The nozzle is drawn larger than life, or nobody would find it on a whole plate. */
const NOZZLE = 2.6;
const NOZZLE_TOP = 8.2 * NOZZLE;

/** Charcoal plastic on the dark plate, as light as its line in the temperatures, or it would sink in. */
const CHARCOAL_LIT = '#737B86';
const colorsOn = (dark: boolean) =>
  HEAD_COLORS.map((color, head) => (dark && !head ? CHARCOAL_LIT : legible(color, dark)));

const CORNERS = [[0, 0], [BED_MM, 0], [BED_MM, BED_MM], [0, BED_MM]] as const;

/** One nozzle for each head, in the color of what it prints. */
const nozzleOf = (color: string, at: number[]): Item => ({
  kind: 'lit',
  closed: true,
  hidden: true,
  shape: new Solid()
    .lathe([[0, 0.2], [0.35, 0.2], [2.6, 4.2]], 32)
    .lathe([[2.6, 4.2], [3.3, 4.2], [3.3, 6.2], [2, 6.2]], 6)
    .lathe([[2, 6.2], [2, 8.2], [0, 8.2]], 32)
    .shape(),
  u: { uAt: at, uBase: light(color), uSkin: [0.4, 0.1] },
});

/** Everything on the plate for one print, and a way to show any moment of it. */
function buildPrint(data: GcodePreviewPayload, dark: boolean) {
  const { segments: a, meta } = data;
  const moves = a.length / 7;
  const colors = colorsOn(dark);
  const shade = (i: number) => colors[a[i + 4]] ?? colors[0];
  const whole = beads(data, shade);
  // How many printed moves come before each one: of all heads, then of each head alone.
  const before = [-1, 0, 1, 2, 3].map((head) => {
    const counts = new Uint32Array(moves + 1);
    for (let m = 0; m < moves; m++)
      counts[m + 1] = counts[m] + Number(!isTravel(a, m * 7) && (head < 0 || a[m * 7 + 4] === head));
    return counts;
  });
  /** What the head is laying down right now, a little thicker and lit, so the eye goes there first. */
  const fresh = colors.map((color, head) => beads(data, () => color, (i) => a[i + 4] === head, 1.5, color).item);
  const spot = [0, 0, 0, NOZZLE];
  const nozzles = colors.map((color) => nozzleOf(color, spot));
  /** Where the nozzle stands, or nothing while no head prints. */
  function show({ head, from, to }: Moment): readonly [number, number, number] | undefined {
    const layer = meta.layerSegmentOffsets.findIndex((start) => start > from) - 1;
    whole.item.range = { first: 0, count: before[0][to] };
    fresh.forEach((item, h) => {
      const counts = before[h + 1];
      item.hidden = h !== head - 1;
      item.range = { first: counts[from], count: counts[to] - counts[from] };
    });
    let last = to - 1;
    while (head && last >= from && (isTravel(a, last * 7) || a[last * 7 + 4] !== head - 1)) last--;
    const stands = head > 0 && last >= from;
    nozzles.forEach((item, h) => (item.hidden = !stands || h !== head - 1));
    if (!stands) return undefined;
    const tip = [a[last * 7 + 2], a[last * 7 + 3], meta.layerZMm[layer] ?? 0] as const;
    spot.splice(0, 3, ...point(...tip));
    return tip;
  }
  return { items: [whole.item, ...fresh, ...nozzles], show };
}

/**
 * The print growing on the lit plate, straight on the page. The label stays pinned to the nozzle
 * however the plate is turned.
 */
export function PrintPlate({
  data,
  moment,
  slate,
  material,
  label,
  ready,
}: {
  data: GcodePreviewPayload;
  moment: Moment;
  slate: boolean;
  /** What the printing head is loaded with. */
  material?: string;
  /** The whole picture in words. */
  label: string;
  /** Called once there is something to see. */
  ready?: () => void;
}) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const tag = useRef<SVGGElement>(null);
  const words = useRef<SVGGElement>(null);
  const stem = useRef<SVGPathElement>(null);
  const [flat, setFlat] = useState(false);
  const shown = useRef(moment);
  shown.current = moment;
  const draw = useRef<() => void>(undefined);

  useEffect(() => {
    const el = canvas.current!;
    const { layerZMm } = data.meta;
    const height = layerZMm[layerZMm.length - 1] ?? 0;
    if (flat) {
      const rig = orbit(el, 3, (camera) => {
        // Its dot would stand at the end of the layer, whichever head is named, so it is left out.
        const { layer } = shown.current;
        sketch(el, camera, {
          view: {
            data, layer, all: true, color: 'Filament', preset: 'iso',
            playing: false, playSpeed: 1, scrubbed: false,
          },
          dark: slate,
          since: 0,
        });
      });
      rig.framePlate(height);
      rig.setCameraPreset('iso');
      draw.current = () => rig.invalidate(true);
      ready?.();
      return () => {
        draw.current = undefined;
        rig.stop();
      };
    }
    let rig: ReturnType<typeof studio>;
    try {
      rig = studio(el, () => setFlat(true), slate, { grip: false, scale: false });
    } catch {
      setFlat(true);
      return;
    }
    const print = buildPrint(data, slate);
    rig.add(print.items);
    let tip: ReturnType<typeof print.show>;
    rig.seen = ({ view: m }: Camera) => {
      if (!tip) {
        tag.current?.setAttribute('visibility', 'hidden');
        return;
      }
      const onScreen = (mmX: number, mmY: number, up: number): readonly [number, number] | null => {
        const [x, y, z] = point(mmX, mmY, up);
        const w = m[3] * x + m[7] * y + m[11] * z + m[15];
        if (w <= 1e-3) return null;
        return [
          ((m[0] * x + m[4] * y + m[8] * z + m[12]) / w + 1) * (el.clientWidth / 2),
          (1 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / w) * (el.clientHeight / 2),
        ] as const;
      };
      const tipScreen = onScreen(tip[0], tip[1], tip[2] + NOZZLE_TOP);
      if (!tipScreen) {
        tag.current?.setAttribute('visibility', 'hidden');
        return;
      }
      tag.current?.setAttribute('visibility', 'visible');
      const [px, py] = tipScreen;
      let boxWidth = 0;
      try {
        boxWidth = words.current?.getBBox().width ?? 0;
      } catch {
        boxWidth = 0;
      }
      const half = boxWidth / 2 + 16;
      const middle = Math.max(half, Math.min(el.clientWidth - half, px));
      // The words stand clear of the plate, above whichever of its edges is behind them.
      let above = py - 24;
      const rim = CORNERS.map(([x, y]) => onScreen(x, y, 0));
      rim.forEach((p0, i) => {
        const p1 = rim[(i + 1) % 4];
        if (!p0 || !p1) return;
        const [x0, y0] = p0;
        const [x1, y1] = p1;
        for (const x of [middle - half, px, middle + half])
          if (x0 !== x1 && x >= Math.min(x0, x1) && x <= Math.max(x0, x1))
            above = Math.min(above, y0 + ((y1 - y0) * (x - x0)) / (x1 - x0));
      });
      const up = Math.max(68, above) - py;
      tag.current?.setAttribute('transform', `translate(${px.toFixed(1)} ${py.toFixed(1)})`);
      stem.current?.setAttribute('d', `M0 -4V${Math.min(-4, up).toFixed(1)}`);
      words.current?.setAttribute('transform', `translate(${(middle - px).toFixed(1)} ${up.toFixed(1)})`);
    };
    draw.current = () => {
      tip = print.show(shown.current);
      rig.updateShadows();
    };
    rig.framePlate(height);
    rig.setCameraPreset('iso');
    draw.current();
    ready?.();
    return () => {
      draw.current = undefined;
      rig.stop();
    };
  }, [data, slate, flat]);

  useEffect(() => draw.current?.(), [moment]);

  return (
    <>
      <canvas key={String(slate) + String(flat)} ref={canvas} role="img" aria-label={label} />
      {!flat && (
        <svg className="print-tag" aria-hidden="true">
          <g ref={tag} visibility="hidden">
            <path ref={stem} className={'temp-line-' + moment.head} />
            <g ref={words}>
              <text y={material ? -36 : -14}>Head {moment.head}</text>
              {material && (
                <text y="-14" className="print-tag-note">
                  printing {material}
                </text>
              )}
            </g>
          </g>
        </svg>
      )}
    </>
  );
}
