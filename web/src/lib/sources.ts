import type { SampleId } from './drawplate';
import { createOpenedFiles } from './openedFiles';

/** Built-in model examples. The rest of the examples are sliced prints. */
export type ModelExample = 'peel-test' | 'nozzle-caddy' | 'support-bridge';
/** A real slice that comes with the site. The others are made by the engine. */
export type SliceExample = 'fit-gauge';

/** Something the studio can show: a built-in example or a file opened in this session. */
export type Source = {
  /** An example is never presented as the visitor's own file, and never offered as a download. */
  origin: 'example' | 'user';
  name: string;
  /** Address of a built-in example, as in /app?sample=tpu-spike. */
  sample?: SampleId | SliceExample | ModelExample;
  /** One line about what the example shows. */
  about?: string;
  /** Opens with the easy-peel switch already on. */
  easyPeel?: boolean;
  file?: File;
  /** Set on opened files. Unique for every open in this tab. */
  version?: number;
  openedAt?: number;
  checked?: { label: string; receiptId?: string };
};

/** The one name each example goes by, wherever it is shown. Short enough for a tab on a phone. */
export const EXAMPLE_NAMES: Record<SampleId | SliceExample | ModelExample, string> = {
  'fit-gauge': 'Prime tower outside',
  'peel-test': 'Overhang peel',
  'nozzle-caddy': '4-color holder',
  'support-bridge': 'Easy-peel supports',
  'tpu-spike': 'TPU too fast',
  'cold-heat': 'Cold nozzle start',
  'clean-four-head': 'Clean 4-head print',
};

export const PRINT_EXAMPLES: Source[] = [
  {
    origin: 'example',
    name: EXAMPLE_NAMES['fit-gauge'],
    sample: 'fit-gauge',
    about: 'A prime tower outside the probed area',
  },
  {
    origin: 'example',
    name: EXAMPLE_NAMES['tpu-spike'],
    sample: 'tpu-spike',
    about: 'Flexible filament pushed too fast',
  },
  {
    origin: 'example',
    name: EXAMPLE_NAMES['cold-heat'],
    sample: 'cold-heat',
    about: 'A head that starts before it is hot',
  },
  {
    origin: 'example',
    name: EXAMPLE_NAMES['clean-four-head'],
    sample: 'clean-four-head',
    about: 'A sliced print with no problems',
  },
];

const PEEL_TEST: Source = {
  origin: 'example',
  name: EXAMPLE_NAMES['peel-test'],
  sample: 'peel-test',
  about: 'See where supports scar, then add a release layer',
};
/** The same part with the switch already on. It is its own source, so the two never share choices. */
const EASY_PEEL: Source = { ...PEEL_TEST, easyPeel: true };

export const MODEL_EXAMPLES: Source[] = [
  PEEL_TEST,
  {
    origin: 'example',
    name: EXAMPLE_NAMES['nozzle-caddy'],
    sample: 'nozzle-caddy',
    about: 'Four colors, one on each head',
  },
];

/** Names from earlier links that still have to open the right example. */
const RENAMED = new Map<string, Source | undefined>([
  ['easy-peel', EASY_PEEL],
  ['support-bridge', EASY_PEEL],
  ['caddy', MODEL_EXAMPLES.find((s) => s.sample === 'nozzle-caddy')],
]);

export function exampleSource(id: string | null): Source | undefined {
  if (!id) return undefined;
  return RENAMED.get(id) ?? [...PRINT_EXAMPLES, ...MODEL_EXAMPLES].find((s) => s.sample === id);
}

export const isModelExample = (source: Source) =>
  MODEL_EXAMPLES.some((s) => s.sample === source.sample);

/** The engine writes these prints itself. The fit gauge is a file, and a model is not a print. */
export const madeByEngine = (source: Source) => !isModelExample(source) && source.sample !== 'fit-gauge';

// Files stay in this list, in memory, until the tab closes. The browser history only stores
// a position in it, which is how Back can return to a file you dropped. The session part keeps
// a history entry from before a reload from pointing at whatever was opened after it.
const files = createOpenedFiles(Date.now().toString(36) + Math.random().toString(36).slice(2));

export const remember = (file: File): string => files.remember(file);

export const recall = (key: unknown): File | undefined => files.recall(key);

export const openedSources = (): Source[] => files.list();

export const noteChecked = (file: File, checked: Source['checked']) => files.note(file, checked);

export const fileSource = (file: File): Source | undefined => files.find(file);

/** "part.gcode.3mf" and "part.gcode" are both "part". */
export const stem = (name: string) =>
  name.replace(/(\.gcode)?\.(3mf|stl|gcode|gco|g)$/i, '') || 'print';
