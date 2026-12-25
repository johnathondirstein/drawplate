import { useEffect, useMemo, useState } from 'react';
import {
  studioWorker,
  isUpdateRequired,
  explainProblem,
  humanVerdictHeadline,
  isOrcaFirst,
  isPlaced,
  known,
  orcaFixRecipe,
  problemHead,
  readFailure,
  unconfirmedHeads,
  wholeFileProblem,
  type GcodePreviewPayload,
  type OrcaRecipe,
  type ReadProblem,
  type SafeGcodePatchResult,
  type SampleId,
  type U1GcodeVerifyReport,
  type ViolationMarker,
} from '../lib/drawplate';
import { plateBook, verifiedRepair } from '../lib/plateChecks';
import type { Artifact } from '../lib/reportFile';
import { GAUGE, gaugeGcode } from '../lib/gauge';
import type { MyU1 } from '../lib/myU1';
import type { Source } from '../lib/sources';
import { namesNozzle, overrideNote, placementOverflow, type Declared } from '../lib/verdictScope';
import type { Coloring, View } from './ToolpathViewport';

/** The nozzle and filaments a check runs against. */
export type CheckOptions = import('../lib/drawplate').CheckOptions;
const AUTOMATIC: CheckOptions = { preset: 'auto' };

type Result = {
  ticket: object;
  bytes: Uint8Array;
  data: GcodePreviewPayload;
  /** The exact options shared by the original and any independently checked copy. */
  used: CheckOptions;
  /** With settings chosen by hand, what the file says without them. */
  declared?: Declared;
};
type Fix = 'working' | 'failed' | SafeGcodePatchResult;

/** A selected archive member supplies both its own bytes and the settings used to read them. */
type Selection = { upload?: Uint8Array; archive?: CheckOptions; plate?: Artifact['plate'] };

/** Check the selected plate. A fixed copy is made only on request. */
export function useCheck(
  source: Source | undefined,
  { upload, archive, plate }: Selection,
) {
  const [result, setResult] = useState<Result>(),
    [saved, setSaved] = useState(false),
    [problem, fail] = useState<{ ticket: object; kind: ReadProblem | 'settings' }>(),
    [attempt, retry] = useState(0);
  const [fix, setFix] = useState<Fix>(),
    [fixed, setFixed] = useState<GcodePreviewPayload>(),
    [previewing, setPreviewing] = useState(false);
  const [request, setRequest] = useState<{ result: Result; show: boolean }>();
  const [layer, setLayer] = useState(1),
    [all, setAll] = useState(true),
    [color, setColor] = useState<Coloring>('Filament');
  const [selected, select] = useState<ViolationMarker>(),
    [focus, setFocus] = useState<ViolationMarker>(),
    [cameraView, setCamera] = useState<View['preset']>('iso'),
    [reset, bump] = useState(0);
  const [playing, play] = useState(false),
    [playSpeed, speed] = useState(1),
    [scrubbed, scrub] = useState(false);

  const key = plate?.entryName ?? '';
  const choices = source ? plateBook(source).choices : undefined;
  const own = choices?.get(key);
  const options = own ?? archive ?? AUTOMATIC;
  const ticket = useMemo(() => ({}), [source, upload, key, archive, own, attempt]);

  useEffect(() => {
    let stale = false;
    setResult(undefined);
    setSaved(false);
    fail(undefined);
    setRequest(undefined);
    setFix(undefined);
    setFixed(undefined);
    setPreviewing(false);
    select(undefined);
    setFocus(undefined);
    setCamera('iso');
    setAll(true);
    setColor('Filament');
    play(false);
    scrub(false);
    if (!source || (source.file && !upload)) return;
    const { sample } = source;
    async function run() {
      let bytes = upload;
      let data: GcodePreviewPayload;
      if (sample === GAUGE.sample) bytes = await gaugeGcode();
      if (stale) return;
      if (!bytes && options === AUTOMATIC) {
        ({ bytes, data } = await studioWorker.checkSample(sample as SampleId));
      } else {
        bytes ??= new TextEncoder().encode((await studioWorker.showcaseGcode(sample as SampleId)).gcode);
        if (stale) return;
        data = await studioWorker.previewGcode(bytes, options);
      }
      // A failed check never retries with a different policy. A comparison needs no 3D data.
      let declared: Declared | undefined;
      if (own && !stale) {
        try {
          const file = await studioWorker.verifyReceipt(bytes, archive ?? AUTOMATIC);
          declared = {
            report: file.report,
            nozzle: namesNozzle(bytes) || archive?.nozzleMm !== undefined,
          };
        } catch (err) {
          // A comparison can fail even when the manual check succeeded. Preserve its narrower claim.
          if (isUpdateRequired(err)) throw err;
        }
      }
      if (stale) return;
      const { markers, layerZMm } = data.meta;
      // A file that is the wrong one, or not all there, has no single spot to look at.
      const first = wholeFileProblem(markers) ?? markers.find(isPlaced) ?? markers[0];
      setResult({ ticket, bytes, data, used: options, declared });
      select(first);
      setLayer(isPlaced(first) && first.layer > 0 ? first.layer : Math.max(1, layerZMm.length));
    }
    run().catch((err) => {
      if (stale) return;
      const why = readFailure(err, upload?.byteLength);
      fail({ ticket, kind: why === 'file' && (archive || own) ? 'settings' : why });
    });
    return () => {
      stale = true;
    };
  }, [ticket, source, upload, options, archive, own]);

  // A new file, plate or setting never shows the previous answer, not even for one frame.
  const current = result?.ticket === ticket ? result : undefined;
  const error = problem?.ticket === ticket ? problem.kind : undefined;
  const original = current?.data;
  const data = previewing && fixed && current ? fixed : original;
  const total = data?.meta.layerZMm.length ?? 0;

  useEffect(() => {
    if (!request || request.result !== current) return;
    let stale = false;
    const { bytes, used } = request.result;
    const show = request.show;
    async function repair() {
      const { patch } = await studioWorker.suggestSafePatch(bytes, used);
      if (stale) return;
      if (!patch.changed || patch.afterReport.verdict !== 'PASS' || placementOverflow(patch.afterReport)) {
        setFix(patch);
        return;
      }
      const copy = await studioWorker.previewGcode(new TextEncoder().encode(patch.patchedGcode), used);
      if (stale) return;
      if (!verifiedRepair(patch, copy)) {
        setFix('failed');
        return;
      }
      setFix(patch);
      setFixed(copy);
      setPreviewing(show);
    }
    repair().catch((err) => {
      if (stale) return;
      if (isUpdateRequired(err)) fail({ ticket, kind: 'update' });
      else setFix('failed');
    });
    return () => {
      stale = true;
    };
  }, [request, current, ticket]);

  function aim(next: View['preset'], m?: ViolationMarker) {
    setCamera(next);
    setFocus(m);
    bump((n) => n + 1);
  }
  function step(n: number) {
    play(false);
    scrub(true);
    setLayer(Math.max(1, Math.min(total, n)));
    if (focus) aim('iso');
  }
  function togglePlayback() {
    if (!playing) {
      if (layer >= total) setLayer(1);
      scrub(true);
      if (focus) aim('iso');
    }
    play(!playing);
  }
  function jump(m: ViolationMarker) {
    setPreviewing(false);
    select(m);
    play(false);
    scrub(false);
    if (m.layer) setLayer(m.layer);
    if (isPlaced(m)) aim('focus', m);
    else aim('iso');
  }
  /** Closer to the chosen problem, or back to the whole print. It works on both copies. */
  function zoom() {
    if (focus || !selected || !isPlaced(selected)) return aim('iso');
    play(false);
    scrub(false);
    if (selected.layer) setLayer(selected.layer);
    aim('focus', selected);
  }
  /**
   * Swaps the two copies in place. The layer that fails stays on the plate, and so does the camera,
   * so the only thing that changes is the problem itself.
   */
  function showFixed(next: boolean) {
    if (next === previewing || (next && !fixed)) return;
    play(false);
    scrub(false);
    setPreviewing(next);
    const layers = (next ? fixed : original)?.meta.layerZMm.length ?? 1;
    const at = selected && isPlaced(selected) && selected.layer ? selected.layer : layer;
    setLayer(Math.max(1, Math.min(layers, at)));
  }

  useEffect(() => {
    if (!playing) return;
    const timer = window.setTimeout(() => {
      if (layer >= total) play(false);
      else setLayer(layer + 1);
    }, 1000 / playSpeed);
    return () => clearTimeout(timer);
  }, [playing, layer, total, playSpeed]);
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (!total || e.altKey || e.ctrlKey || e.metaKey) return;
      if ((e.target as Element).closest?.('input, select, textarea, dialog, button, a, summary, [role="slider"], [tabindex="0"]'))
        return;
      // The support close-up hides the plate, so the arrows must not move its layer unseen.
      if (document.querySelector('.support-detail')) return;
      if (e.key === 'ArrowLeft' || e.key === 'ArrowRight') {
        e.preventDefault();
        step(layer + (e.key === 'ArrowLeft' ? -1 : 1));
      }
    }
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [total, layer, step]);

  const marker =
    !previewing &&
    selected &&
    isPlaced(selected) &&
    (!selected.layer || selected.layer === layer || (all && selected.layer < layer))
      ? selected
      : undefined;
  const view = useMemo<View>(
    () => ({
      data,
      layer,
      all,
      color,
      marker,
      focus,
      playing,
      playSpeed,
      scrubbed,
      preset: cameraView,
    }),
    [data, layer, all, color, marker, focus, playing, playSpeed, scrubbed, cameraView],
  );

  return {
    ticket,
    source,
    /** The bytes on screen, when they came with the site and not from a file. */
    exampleBytes: source?.sample === GAUGE.sample ? current?.bytes : undefined,
    plate,
    plateNumber: plate && plate.total > 1 ? plate.number : undefined,
    original,
    data,
    error,
    declared: current?.declared,
    missingComparison: !!own && !!current && !current.declared,
    repair: (show = false) => {
      if (!current || original?.meta.report.verdict !== 'FAIL' || fix === 'working' || (own && !current.declared)) return;
      setFix('working');
      setRequest({ result: current, show });
    },
    fix: current ? fix : undefined,
    fixed: current ? fixed : undefined,
    previewing: !!current && previewing,
    showFixed,
    saved: !!current && saved,
    setSaved,
    nozzleMm: current?.used.nozzleMm,
    /** The exact settings of this check, for reading a copy of the same print. */
    used: current?.used,
    /** You set the nozzle and filaments by hand. */
    custom: !!own,
    /** What the settings chosen by hand changed, to be read next to the verdict. */
    override: own && original ? overrideNote(original.meta.report, current?.declared) : null,
    /** The nozzle and filaments came from the .gcode.3mf itself. */
    fromArchive: !!archive && current?.used === archive,
    configure: (next?: CheckOptions) => {
      if (next) choices?.set(key, next);
      else choices?.delete(key);
      retry((n) => n + 1);
    },
    again: () => retry((n) => n + 1),
    view,
    total,
    selected: current ? selected : undefined,
    reset,
    setColor,
    setAll,
    aim,
    zoom,
    jump,
    step,
    togglePlayback,
    cycleSpeed: () => speed(playSpeed === 16 ? 1 : playSpeed * 4),
  };
}
export type Check = ReturnType<typeof useCheck>;

/**
 * What to type into Max volumetric speed for one head: its cap with 5% headroom, to two decimals.
 * The fixed copy slows down to the same number, so the page never shows two that almost agree.
 */
export function flowSetting(report: U1GcodeVerifyReport, head: number): string | undefined {
  const cap = report.headFlowCapsMm3S[head - 1];
  // A hair is added before rounding down, because 4.2 times 95 is 398.99999 to a computer.
  return cap > 0 ? (Math.floor(cap * 95 + 1e-6) / 100).toFixed(2) : undefined;
}

/** A flow cap the way every page prints it: "4.20", and "22" when there is nothing to add. */
export const capText = (cap: number) => cap.toFixed(2).replace('.00', '');

/** The Orca recipe for one problem, with the exact flow setting. */
export function fixRecipe(marker: ViolationMarker, report: U1GcodeVerifyReport): OrcaRecipe {
  const recipe = orcaFixRecipe(marker, report);
  if (marker.code !== 'VOLUMETRIC_OVERFLOW') return recipe;
  const value = flowSetting(report, problemHead(marker, report));
  return value ? { ...recipe, setting: `Set it to ${value}`, copyValue: value } : recipe;
}

/** One recipe for each setting to change, however many moves share the same cause. */
function fixRecipes(markers: ViolationMarker[], report: U1GcodeVerifyReport): OrcaRecipe[] {
  const recipes = new Map<string, OrcaRecipe>();
  for (const marker of markers) {
    const recipe = fixRecipe(marker, report);
    const key = [recipe.start, recipe.breadcrumb, recipe.setting].join('|');
    if (!recipes.has(key)) recipes.set(key, recipe);
  }
  return [...recipes.values()];
}

/** Everything the page needs to say about one checked print. */
export function reviewCheck(check: Check) {
  const { original, error, fix, selected } = check;
  const report = original?.meta.report;
  const markers = original?.meta.markers ?? [];
  const patch = typeof fix === 'object' ? fix : undefined;
  const problem = report && selected && explainProblem(selected, report);
  const head = report && selected ? problemHead(selected, report) : 0;
  const cap = (head && report?.headFlowCapsMm3S[head - 1]) || 0;
  const repaired = verifiedRepair(patch, check.fixed) ? patch : undefined;
  return {
    report,
    markers,
    /** The file could not be read as a print at all. */
    unreadable: !!error || report?.verdict === 'INVALID',
    failed: report?.verdict === 'FAIL',
    headline: report && (problem ? problem.headline : humanVerdictHeadline(report, markers)),
    problem,
    kinds: Object.keys(report?.violationCountsByCode ?? {}).length,
    /** The two readings to compare when the problem is melt flow. */
    flow:
      report && selected?.code === 'VOLUMETRIC_OVERFLOW' && cap > 0
        ? {
            before: report.heads[head - 1].peakFlowMm3S,
            after: repaired?.afterReport.heads[head - 1].peakFlowMm3S,
            cap,
          }
        : undefined,
    patch,
    repaired,
    recipes: report?.verdict === 'FAIL' ? fixRecipes(markers, report) : [],
    /** One setting in Orca keeps Print Plate working as usual, so for these it beats a new file. */
    orcaFirst: markers.some((m) => isOrcaFirst(m.code)),
    unconfirmed: report ? unconfirmedHeads(report) : [],
  };
}

/**
 * The nozzle and four filaments to check against. What the file states comes first, and My U1
 * fills in the rest. Nothing is used until it is submitted.
 */
export function useLoadout(check: Check, report: U1GcodeVerifyReport, myU1: MyU1) {
  const [nozzleMm, setNozzle] = useState(() => {
    const stated = report.detectedFromHeaders && report.headNozzleMm.find((n) => n);
    return (check.nozzleMm || stated || myU1.nozzleMm) >= 0.5 ? 0.6 : 0.4;
  });
  const [polymers, set] = useState<string[]>(() =>
    report.headPolymers.map((p, i) => (known(p) ? p : myU1.polymers[i])),
  );
  return {
    nozzleMm,
    setNozzle,
    polymers,
    setHead: (head: number, polymer: string) =>
      set((old) => old.map((p, i) => (i === head - 1 ? polymer : p))),
    submit: () => check.configure({ nozzleMm, polymers }),
  };
}
export type Loadout = ReturnType<typeof useLoadout>;
