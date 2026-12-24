import type { CheckOptions, SlicedArchive } from './drawplate';

/** Pass the original array, including mixed nozzle sizes, without rescanning
 * the entire plate in JS. Rust gives the plate's own headers priority. */
export function archiveSettings(
  info: Pick<SlicedArchive, 'archiveNozzlesMm' | 'archivePolymers' | 'archiveFlowLimitsMm3S'>,
): CheckOptions {
  return {
    sourceArchive: {
      nozzlesMm: info.archiveNozzlesMm,
      polymers: info.archivePolymers,
      flowLimitsMm3S: info.archiveFlowLimitsMm3S,
    },
  };
}
