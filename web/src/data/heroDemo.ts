/**
 * What the engine says about the built-in TPU demo (/app?sample=tpu-spike) and about its fixed copy, so
 * the front page can show an answer without loading the engine. web/test/final-pass.test.mjs runs the
 * engine on the same file and fails when one of these is off.
 */
export const HERO_DEMO = {
  head: 4,
  filament: 'TPU',
  layer: 28,
  flow: 12.82,
  limit: 4.2,
  fixedFlow: 3.99,
  changedLines: 3,
} as const;
