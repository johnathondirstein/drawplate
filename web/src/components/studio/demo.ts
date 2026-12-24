import type { Source } from '../../lib/sources';

/** What the melt jam example is made of. A flow limit means nothing without these two. */
export const DEMO_TPU = 'TPU 95A, 0.6 mm nozzle';

/** Where each example comes from, so nobody takes a built-in file for a real owner's print. */
export const PROVENANCE: Partial<Record<NonNullable<Source['sample']>, string>> = {
  'fit-gauge': 'A real slice (PLA and PETG, 0.6 mm nozzle). It tore on layer 1 on our U1.',
  'peel-test': 'Demo model: overhang bridge, 68 × 30 × 24 mm',
  'nozzle-caddy': 'Demo project: a .3mf set up for a Bambu Lab X1 Carbon',
  'tpu-spike': `Demo test file (${DEMO_TPU}). Made by Drawplate to trigger this check.`,
  'cold-heat': 'Demo test file (PLA and PETG, 0.4 mm nozzle)',
  'clean-four-head': 'Demo test file (PLA, PETG and TPU, 0.6 mm nozzle)',
};
