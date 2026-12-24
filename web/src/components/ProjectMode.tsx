import { useEffect, useMemo, useState } from 'react';
import {
  drawplateWorker,
  studioWorker,
  humanizeDetail,
  type Convert3mfPayload,
  type ProjectMesh,
  type Tone,
} from '../lib/drawplate';
import { onFirstPlate } from '../lib/bedTopography';
import type { MyU1Store } from '../lib/myU1';
import type { Source } from '../lib/sources';

export function binary(bytes: Uint8Array, type: string) {
  return new Blob([bytes.slice()], { type });
}

/** Engine notes in everyday words. */
export function plainNote(note: string) {
  return humanizeDetail(note)
    .replace(
      /\bH([1-4])_([A-Za-z0-9_]+)_([A-Z0-9]+)\b/g,
      (_, head: string, part: string, filament: string) =>
        `${part.replaceAll('_', ' ')} (Head ${head}, ${filament})`,
    )
    .replace(/\bfilament slot\b/gi, 'Color')
    .replace(/\bSlot(s?)\b/g, 'Color$1')
    .replace(/\bsource slot\b/gi, 'color')
    .replace(/\bwould fuse\b/g, 'may bond')
    .replace(/\bpolymer mismatch\b/gi, 'the filament is different')
    .replace(/\bpolymer/g, 'filament');
}

/** The engine's six drawn views, by their place on its sheet. */
export const VIEW = { front: 0, back: 1, above: 2, size: 3, inside: 4, tricky: 5 } as const;

/** The drawn view where a note can be seen, if there is one. */
function viewFor(note: string): number | undefined {
  if (/overhang|thinner/i.test(note)) return VIEW.tricky;
  if (/overlap|colliding/i.test(note)) return VIEW.inside;
  if (/outside/i.test(note)) return VIEW.above;
  if (/adhesion|may tip|floats/i.test(note)) return VIEW.front;
  return undefined;
}

let peelBytes: Promise<Uint8Array> | undefined;
/** The built-in part is asked for once, so changing an option does not fetch it again. */
const peelTest = () =>
  (peelBytes ??= drawplateWorker.samplePeelTestStl().catch((reason: unknown) => {
    peelBytes = undefined;
    throw reason;
  }));

/** "12.0 cm²" */
export const areaText = (cm2: number) => cm2.toFixed(1) + '\u00a0cm²';

/** The layer has real thickness. Only the gap above it is zero, so both are said together. */
export const releaseText = (material: string) =>
  `${material} release layer (0\u00a0mm top gap)`;

type Choices = {
  nozzleMm: number;
  /** Use the filaments in My U1. Off keeps the ones set in the file. */
  match: boolean;
  support: boolean;
  /** For an .stl, which has no colors of its own. */
  head: number;
  scale: number;
};

// File identity survives Back and switching views. A new open, even of the same name, starts fresh.
const rememberedChoices = new WeakMap<Source, Partial<Choices>>();

/**
 * Measures everything on the first plate, which is the plate the 3D view draws.
 */
function measure(mesh?: ProjectMesh | null): { size?: number[]; top: number } {
  const low = [Infinity, Infinity, Infinity],
    high = [-Infinity, -Infinity, -Infinity];
  const p = mesh?.positions ?? [];
  for (let t = 0; t < p.length; t += 9) {
    if (!onFirstPlate(p, t)) continue;
    for (let i = 0; i < 9; i++) {
      const axis = i % 3;
      low[axis] = Math.min(low[axis], p[t + i]);
      high[axis] = Math.max(high[axis], p[t + i]);
    }
  }
  if (high[0] < low[0]) return { top: 0 };
  return { size: high.map((n, axis) => n - low[axis]), top: high[2] };
}

/** "108 × 64 × 24 mm", with a decimal only where it says something. */
export const sizeText = (size: number[]) =>
  size.map((n) => Number(n.toFixed(n < 1 ? 2 : 1))).join(' × ') + '\u00a0mm';

/** Converts one model and keeps the last good result on the plate while options change. */
export function useProject(
  source: Source | undefined,
  upload: Uint8Array | Blob | undefined,
  stl: boolean,
  lost: boolean,
  myU1: MyU1Store,
  /** The nozzle a U1 project file was saved with, when it is one. */
  fileNozzleMm?: number | null,
) {
  // Choices belong to one file. The next file starts from My U1 again.
  const [own, setOwn] = useState<{ source: Source; choices: Partial<Choices> }>();
  const picked = own && own.source === source ? own.choices : source && rememberedChoices.get(source);
  // With no printer linked and no nozzle of your own saved, the file's own size stands.
  const fromFile = !myU1.nozzleSet && (fileNozzleMm === 0.4 || fileNozzleMm === 0.6);
  const { nozzleMm, match, support, head, scale }: Choices = {
    nozzleMm: fromFile ? fileNozzleMm : myU1.setup.nozzleMm,
    match: source?.origin === 'user' && (stl || (myU1.origin !== 'stock' && myU1.origin !== 'partial')),
    // The easy-peel example opens showing the one thing it is about.
    support: !!source?.easyPeel || source?.sample === 'support-bridge',
    head: 1,
    scale: 1,
    ...picked,
  };
  function pick(choices: Partial<Choices>) {
    if (!source) return;
    const next = { ...rememberedChoices.get(source), ...choices };
    rememberedChoices.set(source, next);
    setOwn({ source, choices: next });
  }
  // Heads the file does not use still hold what is loaded on this printer. The peel test is
  // built for this printer, so it uses them too.
  const polymers =
    match || source?.origin === 'user' || source?.sample === 'peel-test'
      ? myU1.setup.polymers
      : undefined;

  const [result, show] = useState<{ source: Source; key: string; data: Convert3mfPayload }>(),
    [failed, fail] = useState<{ source: Source; key: string; reason: unknown }>(),
    [busy, work] = useState(false),
    [exportedKey, setExportedKey] = useState<string>(),
    [attempt, retry] = useState(0),
    [png, setPng] = useState('');
  /** How much of the model is showing, from the plate up. 100 is all of it. */
  const [share, cutAt] = useState(100),
    [spot, aim] = useState<{ view: number }>();

  // Compared by value, so a live printer that reports the same spools changes nothing here.
  const loadout = polymers?.join('|') ?? '';
  /** Every setting a conversion depends on. An answer made with any other one is never shown. */
  const key = [nozzleMm, match, support, head, scale, loadout, stl, attempt].join('/');

  useEffect(() => cutAt(100), [source]);

  useEffect(() => {
    let stale = false;
    fail(undefined);
    setExportedKey(undefined);
    aim(undefined);
    if (!source || (source.file && !upload)) {
      work(false);
      return;
    }
    const from = source;
    const asked = key;
    work(true);
    const supports = { enableSupports: support, promoteZeroScarSupport: support };
    const converted =
      stl && polymers
        ? (from.sample === 'peel-test' ? peelTest() : Promise.resolve(upload!)).then((bytes) =>
            studioWorker.convertStl({
              bytes,
              nozzleMm,
              targetHead: head,
              polymers,
              unitScale: scale,
              ...supports,
            }),
          )
        : studioWorker.convert3mf({
            bytes: upload,
            useShowcase: from.sample === 'nozzle-caddy',
            useSupportShowcase: from.sample === 'support-bridge',
            nozzleMm,
            polymers,
            preserveSourceLoadout: !match,
            ...supports,
          });
    converted
      .then((data) => {
        if (!stale) show({ source: from, key: asked, data });
      })
      .catch((reason: unknown) => {
        if (!stale) fail({ source: from, key: asked, reason });
      })
      .finally(() => {
        if (!stale) work(false);
      });
    return () => {
      stale = true;
      // Nobody will see this answer, so the next one does not have to wait for it. An answer that has
      // already arrived leaves the worker warm.
      studioWorker.cancelPending();
    };
  }, [source, upload, key]);

  const failure = failed && failed.source === source && failed.key === key ? failed : undefined;
  const error = failure
    ? failure.reason instanceof Error ? failure.reason.message : String(failure.reason)
    : undefined;
  const data =
    error === undefined && result && result.source === source && result.key === key
      ? result.data
      : undefined;
  /** The same file is being converted again with a changed setting. */
  const pending = !data && error === undefined && !!source && result?.source === source;
  const pixels = data?.xrayPngBytes;
  useEffect(() => {
    if (!pixels?.length) return;
    const url = URL.createObjectURL(binary(pixels, 'image/png'));
    setPng(url);
    return () => {
      URL.revokeObjectURL(url);
      setPng('');
    };
  }, [pixels]);

  // Without triangles, or without WebGL, the six drawn views still show the whole project.
  const mesh = lost ? undefined : (data?.mesh ?? undefined);
  const { size, top } = useMemo(() => measure(data?.mesh), [data?.mesh]);
  const height = (top * share) / 100;
  return {
    source,
    stl,
    data,
    error,
    failure: failure?.reason,
    busy,
    pending,
    /** Changes whenever a setting does. Anything derived from an older one is out of date. */
    key,
    /** The nozzle size shown is the one saved in the file. */
    nozzleFromFile: fromFile && picked?.nozzleMm === undefined,
    png,
    dropPng: () => setPng(''),
    choices: { nozzleMm, match, support, head, scale },
    pick,
    /** What My U1 holds, when this conversion used it. */
    polymers,
    mesh,
    /** Width, depth and height in mm. Very large models come without triangles to measure. */
    size,
    /** Points at one drawn view. A new object each time, so asking twice works. */
    inspect: (view: number) => aim({ view }),
    spot,
    height,
    share,
    cutAt,
    cut: mesh && share < 100 ? height : undefined,
    exported: exportedKey === key,
    setExported: (saved: boolean) => setExportedKey(saved ? key : undefined),
    again: () => retry((n) => n + 1),
  };
}
export type Project = ReturnType<typeof useProject>;

/** One thing to read, and the drawn view that shows it. */
export type Note = { text: string; view?: number };

/**
 * What the engine said about one conversion, sorted by how much it matters. A problem stops the
 * save. A warning is worth reading first. Everyday advice about overhangs or thin walls is
 * neither, so it is left out.
 */
export function reviewProject(project: Project) {
  const { stl, data, choices, png, polymers } = project;
  if (!data) return undefined;
  const { receipt, fidelityDiff: diff, xrayReport: xray } = data.report;
  const slots = receipt.mappedSlots;
  const note = (raw: string): Note => ({
    text: plainNote(raw),
    view: png ? viewFor(raw) : undefined,
  });

  const problems: Note[] = [];
  if (!diff.fitsU1Bed)
    problems.push({ ...note('outside'), text: 'Part of this model does not fit the U1 plate.' });
  if (!stl && diff.sourceObjects !== diff.outputObjects)
    problems.push({ text: 'Some parts did not come across.' });
  if (xray?.collidingPartPairs)
    problems.push({ ...note('overlap'), text: 'Some parts overlap.' });
  const supportStabilizedWarnings: Note[] = [];
  for (const raw of xray?.blockingIssues ?? []) {
    // The lines above already say these two in plainer words.
    if (/colliding|overlapping/i.test(raw) || (!diff.fitsU1Bed && /outside/i.test(raw))) continue;
    // Supports exist specifically to hold up overhanging/top-heavy shapes; keep as a warning when supports are on.
    if (choices.support && /may tip|floats above/i.test(raw)) {
      supportStabilizedWarnings.push(note(raw));
      continue;
    }
    problems.push(note(raw));
  }

  const warnings: Note[] = [
    ...supportStabilizedWarnings,
    ...slots.flatMap((s): Note[] =>
      s.dockedReloadAtZMm == null
        ? []
        : [
            {
              text: `Head ${s.assignedToolhead + 1} needs a new spool at ${Number(s.dockedReloadAtZMm.toFixed(2))} mm. Confirm the pause in Orca before printing.`,
            },
          ],
    ),
    ...[...new Set([...receipt.polymerWarnings, ...diff.warnings])]
      .filter((raw) => !/manual reload/i.test(raw) && (diff.fitsU1Bed || !/outside/i.test(raw)))
      .map(note),
  ];

  const status = receipt.supportStatus;
  const releaseSupport = data.report.releaseSupport ?? receipt.releaseSupport ?? null;
  const scarMap = data.report.scarMap ?? null;
  // A release layer the file already had is only in the support status.
  const releaseHead =
    releaseSupport?.applied && releaseSupport.head
      ? releaseSupport.head
      : status?.active
        ? (status.interfaceExtruder ?? undefined)
        : undefined;
  // A spool that only prints supports is not one of the model's colors. With the release layer on,
  // the engine names its head. With it off, it is a spool from the first layer that no part uses.
  const spare = status?.eligible && !status.active && !receipt.preservedPaintTriangles;
  const supports = slots.filter(({ assignedToolhead, zRangeMm }) => {
    const head = assignedToolhead + 1;
    return head === releaseHead || (spare && !zRangeMm[0] && !diff.outputExtruders.includes(head));
  });
  const model = slots.filter((s) => !supports.includes(s));
  const partMaterial = model[0]?.u1Material ?? 'PLA';
  const release = releaseHead
    ? {
        head: releaseHead,
        // Only the examples get this far without a list, and they run on PLA and PETG.
        material:
          releaseSupport?.material ??
          slots.find((s) => s.assignedToolhead + 1 === releaseHead)?.u1Material ??
          polymers?.[releaseHead - 1] ??
          (partMaterial.startsWith('PETG') ? 'PLA' : 'PETG'),
      }
    : undefined;

  // Off in the saved copy: nothing will hold the overhangs up. A .3mf may have had them on.
  // It reads what this copy was made with, not the switch, so a drawing of it never runs ahead.
  const supportsOff =
    !release &&
    !releaseSupport?.requested &&
    (stl || /supports are off/i.test(status?.reason ?? ''));

  /** Each head this file uses and what it holds, in head order. */
  const active = [1, 2, 3, 4].flatMap((head) => {
    if (stl)
      return head === choices.head
        ? [{ head, material: polymers?.[head - 1] ?? partMaterial }]
        : release?.head === head
          ? [release]
          : [];
    const material =
      release?.head === head
        ? release.material
        : slots.find((s) => s.assignedToolhead + 1 === head)?.u1Material;
    return material ? [{ head, material }] : [];
  });

  const heads = [...new Set(model.map((s) => s.assignedToolhead))];
  const unsure = stl && !!diff.suspectedUnit && choices.scale === 1;
  // Plain models and projects already made for the U1 have nothing foreign in them, and the engine
  // does not name the source printer. Bambu start code proves it, and the example is a Bambu file.
  const foreign =
    project.source?.sample === 'nozzle-caddy' || receipt.strippedGcodeTokens.length > 0;
  // An .stl with overhangs and supports off is saved as asked, but it is not a clean pass.
  const overhang = scarMap?.totalAreaCm2 ?? 0;
  const bare = stl && !release && !releaseSupport?.requested && overhang > 0;
  let title: string, sentence: string;
  if (problems.length) {
    title = 'This model needs a fix first';
    sentence = 'Saving is off until this is fixed in the model.';
  } else if (unsure) {
    title = 'Is this model the right size?';
    sentence =
      'It is very small. If it was exported in inches or meters, you can scale it up below.';
  } else if (receipt.assumedObjectFilaments) {
    title = 'Check which filament each part uses';
    sentence = 'Open the copy in Snapmaker Orca and review the parts before slicing.';
  } else if (warnings.length) {
    title = 'Review before slicing';
    sentence = 'You can save the project and check these settings in Snapmaker Orca.';
  } else if (release) {
    title = 'Easy-peel is on';
    // PVA is washed off in water. PETG and PLA only bond weakly to each other.
    sentence =
      `Head\u00a0${release.head} is assigned to the support contact layer. Check its path in Orca after slicing. ` +
      (release.material === 'PVA'
        ? 'PVA dissolves in water.'
        : `${partMaterial} and ${release.material} generally separate more easily.`);
  } else if (bare) {
    title = 'Overhang needs support';
    sentence = `Set for ${partMaterial} on Head\u00a0${choices.head} with your ${choices.nozzleMm}\u00a0mm nozzle, but supports are off. ${areaText(overhang)} of overhang is steep enough to need them.`;
  } else if (stl) {
    title = `Centered & wired to Head\u00a0${choices.head}`;
    sentence = `Ready for Snapmaker Orca in ${partMaterial} with your ${choices.nozzleMm}\u00a0mm nozzle.`;
    if (releaseSupport?.requested)
      sentence += ' Normal supports are on, without a release layer. The reason is below.';
  } else if (model.length === 4 && heads.length === 4) {
    title = 'Converted for your 4-head U1';
    sentence = 'Ready to open and slice in Snapmaker Orca.';
  } else {
    const colors = model.length === 1 ? 'color' : 'colors';
    title = `${model.length} ${colors} ready for your U1`;
    sentence = 'Ready to open and slice in Snapmaker Orca.';
  }
  // Supports were asked for and no release layer could be planned. That has to be said out loud.
  const releaseBlocked =
    choices.support && !release && !!releaseSupport?.requested && !releaseSupport.applied;
  if (releaseBlocked && overhang > 0 && !warnings.some((w) => /release|easy-peel/i.test(w.text))) {
    warnings.push({
      text: 'The release layer is off. Regular supports may leave marks on the part.',
    });
    if (!problems.length && !unsure && !receipt.assumedObjectFilaments) {
      title = 'Review before slicing';
      sentence = 'You can save the project and check these settings in Snapmaker Orca.';
    }
  }
  const tone: Tone = problems.length || unsure || warnings.length || bare || receipt.assumedObjectFilaments ? 'warn' : 'pass';

  return {
    tone,
    title,
    sentence,
    problems,
    warnings,
    slots,
    /** How many colors the model itself prints in. */
    colors: model.length,
    /** Spools that print supports and no part of the model. */
    supports,
    release,
    releaseBlocked,
    supportsOff,
    scarMap,
    releaseSupport,
    active,
    /** The file came with another printer's profile, and the copy has the U1's instead. */
    foreign,
    /** An .stl so small that it was probably exported in another unit. */
    unsure,
    partMaterial,
    status,
    diff,
    xray,
    receipt,
  };
}
export type ProjectReview = NonNullable<ReturnType<typeof reviewProject>>;
