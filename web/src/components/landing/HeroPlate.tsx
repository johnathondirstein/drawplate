import { useEffect, useRef, useState } from 'react';
import { TOWER } from '../../data/measured';
import { HEAD_COLORS } from '../../lib/basics';
import { GAUGE, gaugeBeads, type GaugeBeads } from '../../lib/gauge';
import { bead, Box, light, RUN_BYTES, Solid, type Camera, type Item, type Vec } from '../gl';
import { point, studio } from '../studio';
import { legible, tones } from '../toolpath';

const [LEFT, FRONT, RIGHT, BACK] = GAUGE.probed;
const [DX, DY] = GAUGE.move;
/** How long the tower takes to move, and how long the page waits before it shows that once. */
const MOVE_MS = 1300;
const HOLD_MS = 1700;
/** The tower lifts off, travels and sets down, so nobody reads it as sliding through the parts. */
const LIFT_MM = 16;
/** A picture that takes this long, this many times in a row, means the machine cannot keep up. */
const SLOW_MS = 140;

const ease = (t: number) => (t < 0.5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2);

/** The line the printer probes inside, as flat dashes that keep their size in millimeters. */
function probedLine(color: string): Item {
  const s = new Solid();
  const dash = (x0: number, y0: number, x1: number, y1: number) =>
    s.quad([point(x0, y0, 0.12), point(x1, y0, 0.12), point(x1, y1, 0.12), point(x0, y1, 0.12)], [[0, 1, 0]]);
  const w = 0.6;
  for (let x = LEFT; x < RIGHT; x += 6)
    for (const y of [FRONT, BACK]) dash(x, y - w, Math.min(RIGHT, x + 3.6), y + w);
  for (let y = FRONT; y < BACK; y += 6)
    for (const x of [LEFT, RIGHT]) dash(x - w, y, x + w, Math.min(BACK, y + 3.6));
  return { kind: 'flat', shape: s.shape(), order: 0.4, lift: 1, u: { uBase: light(color) } };
}

const heightOf = (layer: number) => GAUGE.firstLayerMm + (layer - 1) * GAUGE.layerMm;

/** The spot on the tower that reaches furthest past the line, and its height. The reading is pinned to it. */
function farCorner({ count, tower, at, layer }: GaugeBeads): readonly [number, number, number] {
  let best: readonly [number, number, number] = [RIGHT, BACK, 0];
  for (let i = count - tower; i < count; i++) {
    const [x, y] = [at[2 * count + i] / 100, at[3 * count + i] / 100];
    if (x + y > best[0] + best[1]) best = [x, y, heightOf(layer[i])];
  }
  return best;
}

type Piece = { item: Item; own: Vec; tower: boolean; outside: boolean };

/** One batch for each head, and for the tower also one for the part that stands outside the line. */
function pieces(print: GaugeBeads, dark: boolean): Piece[] {
  const { count, tower, at, layer, head } = print;
  const groups = new Map<string, number[]>();
  for (let i = 0; i < count; i++) {
    const isTower = i >= count - tower;
    const x = (at[i] + at[2 * count + i]) / 200;
    const y = (at[count + i] + at[3 * count + i]) / 200;
    const key = [head[i], isTower, isTower && (x > RIGHT || y > BACK)].join();
    const group = groups.get(key);
    if (group) group.push(i);
    else groups.set(key, [i]);
  }
  return [...groups].map(([key, list]) => {
    const [h, isTower, outside] = key.split(',');
    const runs = new ArrayBuffer(list.length * RUN_BYTES);
    const numbers = new Float32Array(runs);
    const colors = new Uint8Array(runs);
    const casts = new Box();
    list.forEach((i, n) => {
      const [x0, y0, x1, y1] = [0, 1, 2, 3].map((c) => at[c * count + i] / 100);
      const z = heightOf(layer[i]);
      numbers.set([x0, y0, x1, y1, z, 0.75], (n * RUN_BYTES) / 4);
      colors.fill(255, n * RUN_BYTES + 24, n * RUN_BYTES + 28);
      casts.add(x0, z, -y0).add(x1, z, -y1);
    });
    const own = light(legible(HEAD_COLORS[Number(h)], dark));
    const item: Item = {
      kind: 'bead',
      shape: { ...bead(list.length < 12000), runs },
      closed: true,
      casts,
      u: { uBase: own, uSkin: [0.46, 0], uAt: [0, 0, 0, 1], uGlow: [0, 0, 0] },
    };
    return { item, own, tower: isTower === 'true', outside: outside === 'true' };
  });
}

const mix = (a: Vec, b: Vec, t: number): Vec => [0, 1, 2].map((i) => a[i] + (b[i] - a[i]) * t) as unknown as Vec;

/**
 * The hero: the fit gauge as it was sliced, and the same plate once Drawplate has moved its tower. The
 * tower moves by itself once. After that the two buttons decide.
 */
export function HeroPlate({ slate }: { slate: boolean }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const tag = useRef<SVGGElement>(null);
  const words = useRef<SVGGElement>(null);
  const stem = useRef<SVGPathElement>(null);
  const reading = useRef<SVGTextElement>(null);
  const [print, setPrint] = useState<GaugeBeads>();
  const [flat, setFlat] = useState(false);
  const [moved, setMoved] = useState(false);
  const movedRef = useRef(false);
  /** 0 where the slicer put it, 1 where Drawplate moves it. Kept over a change of theme. */
  const place = useRef(0);
  const go = useRef<(to: number) => void>(undefined);
  const chosen = useRef(false);

  useEffect(() => {
    let gone = false;
    gaugeBeads().then(
      (beads) => !gone && setPrint(beads),
      () => !gone && setFlat(true),
    );
    return () => {
      gone = true;
    };
  }, []);

  useEffect(() => {
    if (flat) return;
    const el = canvas.current!;
    let rig: ReturnType<typeof studio>;
    try {
      rig = studio(el, () => setFlat(true), slate, { grip: false, scale: false });
    } catch {
      setFlat(true);
      return;
    }
    const { fault } = tones(slate);
    const danger = light(fault);
    const all = print ? pieces(print, slate) : [];
    rig.add([probedLine(slate ? '#F1F4F7' : '#12161B'), ...all.map((p) => p.item)]);

    /** Puts the tower at `t` of the way, with the red leaving it as it crosses the line. */
    function put(t: number) {
      place.current = t;
      const s = ease(t);
      const at = [DX * s, LIFT_MM * Math.sin(Math.PI * t), -DY * s, 1];
      for (const p of all) {
        if (!p.tower) continue;
        p.item.u!.uAt = at;
        if (!p.outside) continue;
        p.item.u!.uBase = mix(danger, p.own, s);
        p.item.u!.uGlow = mix(light(fault, 0.35), [0, 0, 0], s);
      }
      const left = TOWER.outsideProbedAreaMm * (1 - s);
      if (reading.current) reading.current.textContent = `${left < 0.05 ? '0' : left.toFixed(1)} mm`;
      tag.current?.setAttribute('data-safe', String(left < 0.05));
    }
    put(movedRef.current ? 1 : 0);

    // The reading stays pinned to the tower's corner however the plate is turned, and inside the picture.
    const corner = print && farCorner(print);
    tag.current?.setAttribute('visibility', corner ? 'visible' : 'hidden');
    rig.seen = ({ view: m }: Camera) => {
      if (!corner) return;
      const onScreen = (dx: number, dy: number, up: number): [number, number] | null => {
        const [x, y, z] = point(corner[0] + dx, corner[1] + dy, corner[2] + up);
        const w = m[3] * x + m[7] * y + m[11] * z + m[15];
        if (w <= 1e-3) return null;
        return [
          ((m[0] * x + m[4] * y + m[8] * z + m[12]) / w + 1) * (el.clientWidth / 2),
          (1 - (m[1] * x + m[5] * y + m[9] * z + m[13]) / w) * (el.clientHeight / 2),
        ];
      };
      const s = ease(place.current);
      const targetScreen = onScreen(DX * s, DY * s, LIFT_MM * Math.sin(Math.PI * place.current));
      const baseScreen = onScreen(0, 0, 0);
      if (!targetScreen) {
        tag.current?.setAttribute('visibility', 'hidden');
        return;
      }
      tag.current?.setAttribute('visibility', 'visible');
      const [px, py] = targetScreen;
      // The words keep the height they start at, clear of the plate's edge. Only the stem grows.
      const up = Math.min(0, (baseScreen ? baseScreen[1] : py) - py);
      tag.current?.setAttribute('transform', `translate(${px.toFixed(1)} ${py.toFixed(1)})`);
      stem.current?.setAttribute('d', `M0 0V${(up - 60).toFixed(1)}`);
      let boxWidth = 0;
      try {
        boxWidth = words.current?.getBBox().width ?? 0;
      } catch {
        boxWidth = 0;
      }
      const half = boxWidth / 2 + 16;
      const inside = Math.max(half, Math.min(el.clientWidth - half, px)) - px;
      words.current?.setAttribute('transform', `translate(${inside.toFixed(1)} ${up.toFixed(1)})`);
    };

    go.current = (to) => {
      const from = place.current;
      if (from === to) return;
      if (matchMedia('(prefers-reduced-motion: reduce)').matches) {
        put(to);
        rig.updateShadows();
        return;
      }
      const start = performance.now();
      let [last, slow] = [start, 0];
      rig.animate = () => {
        const now = performance.now();
        slow = now - last > SLOW_MS ? slow + 1 : 0;
        last = now;
        if (slow === 3) {
          // Pictures of the same two plates, so the page never stutters.
          setFlat(true);
          return false;
        }
        const t = Math.min(1, (now - start) / MOVE_MS);
        if (t === 1) rig.animate = undefined;
        put(from + (to - from) * t);
        rig.updateShadows();
        return t < 1;
      };
      rig.updateShadows();
    };

    rig.framePlate(heightOf(GAUGE.layers));
    rig.setCameraPreset('iso');
    rig.updateShadows();
    return () => {
      go.current = undefined;
      rig.stop();
    };
  }, [print, slate, flat]);

  // Shown once, and only to someone who has not touched the buttons and has not asked for less motion.
  useEffect(() => {
    if (!print || flat || matchMedia('(prefers-reduced-motion: reduce)').matches) return;
    const timer = setTimeout(() => !chosen.current && show(true), HOLD_MS);
    return () => clearTimeout(timer);
  }, [print, flat]);

  function show(next: boolean) {
    movedRef.current = next;
    setMoved(next);
    go.current?.(next ? 1 : 0);
  }
  const pick = (next: boolean) => () => {
    chosen.current = true;
    show(next);
  };

  return (
    <div className="plate" data-ready={!!print || flat}>
      <div className="plate-view">
        {flat ? (
          <img
            src={`${import.meta.env?.BASE_URL || '/'}demo/plate-${moved ? 'moved' : 'sliced'}-${slate ? 'dark' : 'light'}.webp`}
            alt=""
            fetchPriority="high"
            decoding="async"
          />
        ) : (
          <>
            <canvas key={String(slate)} ref={canvas} aria-hidden="true" />
            <svg className="plate-tag" aria-hidden="true">
              <g ref={tag} data-safe={moved}>
                <circle r="4" />
                <path ref={stem} d="M0 0V-60" />
                <g ref={words}>
                  <text y="-92" ref={reading}>
                    {TOWER.outsideProbedAreaMm} mm
                  </text>
                  <text y="-70" className="plate-tag-note">
                    past the probed area
                  </text>
                </g>
              </g>
            </svg>
          </>
        )}
        <p className="sr-only" role="status">
          {moved
            ? 'Drawplate’s copy: the prime tower now stands inside the area the printer probes.'
            : `As sliced: the prime tower reaches ${TOWER.outsideProbedAreaMm} mm outside the area the printer probes.`}
        </p>
      </div>
      <div className="plate-bar">
        <div className="seg" role="group" aria-label="Prime tower">
          <button type="button" aria-pressed={!moved} onClick={pick(false)}>
            As sliced
          </button>
          <button type="button" aria-pressed={moved} onClick={pick(true)}>
            Moved by Drawplate
          </button>
        </div>
        <p>{moved ? 'Not print-tested yet.' : 'My prime tower stuck out. Layer 1 tore.'}</p>
      </div>
    </div>
  );
}
