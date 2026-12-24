import { SCAR_RELEASE, type ProjectMesh, type ScarMapSummary } from '../../lib/drawplate';
import type { Project, ProjectReview } from '../ProjectMode';

/** What the before and after picture shows. */
export type Card = {
  name: string;
  mesh: ProjectMesh;
  scarMap: ScarMapSummary;
  release: { head: number; material: string };
  nozzleMm: number;
  heads: { head: number; material: string; color: string }[];
  /** Settings that differ between the two halves besides the release layer itself. */
  otherChanges: string[];
};

/** What the engine sets with a release layer it adds, so the filament is not the only change. */
const RELEASE_SETTINGS = ['no support gap', 'solid contact layers'];

/** What the picture needs to know about the open model, or nothing until a release layer is on. */
export function shareCard(
  { source, mesh, choices, polymers }: Project,
  { scarMap, release, releaseSupport, active }: ProjectReview,
  /** The filaments in My U1, for heads the file says nothing about. */
  loaded: string[],
  /** More settings that changed, in a few plain words each, such as "3 walls instead of 2". */
  alsoChanged: string[] = [],
): Card | undefined {
  if (!source || !release || !mesh?.scarClasses || !scarMap || !(scarMap.totalAreaCm2 > 0))
    return undefined;
  return {
    name: source.name,
    mesh,
    scarMap,
    release,
    nozzleMm: choices.nozzleMm,
    heads: [1, 2, 3, 4].map((head) => ({
      head,
      material:
        release.head === head
          ? release.material
          : (active.find((a) => a.head === head)?.material ??
            polymers?.[head - 1] ??
            loaded[head - 1]),
      color: release.head === head ? SCAR_RELEASE : mesh.colors[head - 1],
    })),
    // A release layer the file already had keeps the file's own settings.
    otherChanges: [...(releaseSupport?.applied ? RELEASE_SETTINGS : []), ...alsoChanged],
  };
}
