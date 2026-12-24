import type { BayStatus } from '../lib/watch';

const bay = (
  head: number,
  material: string,
  colorHex: string,
  [hotendMinC, hotendMaxC, firstLayerTempC]: [number, number, number],
  pressureAdvance: number,
  state: 'PARKED' | 'ACTIVATE',
): BayStatus => ({
  head,
  side: head < 3 ? 'left' : 'right',
  filamentDetected: true,
  // Head 4 is fed by hand, past the feeder, and the sensor at the nozzle still sees it.
  channelState: head === 4 ? 'wait_insert' : 'load_finish',
  feed: 'loaded',
  material,
  materialSource: 'rfid',
  colorHex,
  nozzleMm: 0.6,
  nozzleSource: 'printer-config',
  rfid: { present: true, hotendMinC, hotendMaxC, firstLayerTempC },
  pressureAdvance,
  dock: { state, healthy: true },
});

/** The four bays of that printer, as it reported them. */
export const CAPTURED_BAYS: BayStatus[] = [
  bay(1, 'PETG-CF', '#606068', [240, 270, 255], 0.011, 'PARKED'),
  bay(2, 'PETG HF', '#FB7E1B', [240, 260, 245], 0.014, 'PARKED'),
  bay(3, 'PLA Matte', '#FFFFFF', [190, 230, 230], 0.015, 'ACTIVATE'),
  bay(4, 'TPU 95A HF', '#000000', [200, 250, 230], 0.14, 'PARKED'),
];

/**
 * Readings taken from one real Snapmaker U1 (fixtures/u1/u1_hardware_snapshot_real.json and
 * spec/facts.json). The Watch page shows them, labelled as captured, when no printer is connected.
 */
export const CAPTURED_U1 = {
  /** What the slicer assumes for a head change, and what ten real ones took. */
  swapNominalS: 5.0,
  swapMedianS: 11.3,
  swapsTimed: 10,
  heads: [
    { head: 1, switches: 198, errors: 0 },
    { head: 2, switches: 291, errors: 1 },
    { head: 3, switches: 204, errors: 0 },
    { head: 4, switches: 343, errors: 0 },
  ],
  origin: { x: 227.2, y: 293.6 },
  homing: { dxHomeMm: -0.1, dyHomeMm: 0, radialMm: 0.1, limitMm: 0.4, ok: true },
} as const;

/** 40 mm per turn over 200 full steps of 64 microsteps each. */
export const COREXY_MICROSTEP_UM = 3.125;

/** XY shift in millimetres: a normal settle, the warning limit and the recorded Run 3 detach. */
export const RESUME_SHIFT = {
  normalMm: 0.08,
  limitMm: 0.5,
  detachMm: 8.41,
  motorCyclesA: 10,
  motorCyclesB: -11,
} as const;
