import { useEffect, useState } from 'react';
import {
  drawplateWorker,
  type SplitPlatesPayload,
  type SplitPlateSummary,
} from '../../lib/drawplate';
import type { MyU1Store } from '../../lib/myU1';
import type { Project } from '../ProjectMode';

/** The engine's note that two filaments cannot share a bed. The split answers it, so it is not repeated. */
export const bedClash = (note: string) => /no shared bed temperature/i.test(note);

/** A split plate is ready only when one bed temperature suits everything on it. */
export const plateReady = (p: SplitPlateSummary) => p.compatible && !p.unresolved;

const listed = (names: string[]) =>
  names.length > 1 ? `${names.slice(0, -1).join(', ')} and ${names.at(-1)}` : names[0];

/** What a project on several plates means, and the button that leads to them. */
export function splitOffer({ report, plates }: SplitPlatesPayload) {
  if (!report.needsSplit || plates.length < 2) return undefined;
  const n = report.plates.length;
  const beds = report.plates
    .filter(plateReady)
    .sort((a, b) => b.bedWindowC[0] - a.bedWindowC[0])
    .map((p) => {
      const [floor, limit] = p.bedWindowC;
      const names = listed(p.polymersUsed);
      return `${names} ${p.polymersUsed.length > 1 ? 'need' : 'needs'} a ${floor} to ${limit}\u00a0°C bed.`;
    });
  const ready = beds.length === n;
  return {
    title: 'These filaments need separate plates',
    sentence: [...beds, ready ? 'One plate cannot do both.' : 'Not every part can be separated yet.'].join(' '),
    label: ready ? `Split into ${n} plates` : 'See the split plates',
  };
}

/** The split of one project, shared by the answer at the top and the plates below it. */
export type PlateSplit = {
  payload?: SplitPlatesPayload;
  /** Still being worked out. */
  pending: boolean;
  found?: ReturnType<typeof splitOffer>;
};

/** Checks which filaments can share a bed temperature on layer 1, and splits the plate when they cannot. */
export function usePlateSplit(project: Project, myU1: MyU1Store): PlateSplit {
  const [answer, setAnswer] = useState<{ bytes: Uint8Array; split?: SplitPlatesPayload }>();
  const assumed = !!project.data?.report.receipt.assumedObjectFilaments;
  const bytes = assumed || project.stl ? undefined : project.data?.output3mfBytes;
  const matchU1 = project.choices.match;
  const polymersKey = matchU1 ? myU1.setup.polymers.join(',') : 'file';

  useEffect(() => {
    let stale = false;
    if (!bytes?.length) return;
    drawplateWorker
      .splitPlates3mf({
        bytes,
        nozzleMm: project.choices.nozzleMm,
        polymers: matchU1 ? myU1.setup.polymers : undefined,
      })
      .then((res) => {
        if (!stale) setAnswer({ bytes, split: res });
      })
      .catch(() => {
        if (!stale) setAnswer({ bytes });
      });
    return () => {
      stale = true;
    };
  }, [bytes, project.choices.nozzleMm, matchU1, polymersKey]);

  // An answer about an older conversion is never shown.
  const payload = bytes && answer?.bytes === bytes ? answer.split : undefined;
  return {
    payload,
    pending: !!bytes?.length && answer?.bytes !== bytes,
    found: payload && splitOffer(payload),
  };
}
