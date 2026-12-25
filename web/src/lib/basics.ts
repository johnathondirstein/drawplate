// The few values every page needs. They sit apart from drawplate.ts, so the front page does not have
// to load the engine code to draw a link or a filament color.

export const REPO_URL = 'https://github.com/johnathondirstein/drawplate';
/** True since the project opened. Set to false, no page links to the source, so nobody meets a 404. */
export const REPO_PUBLIC = true;
/**
 * Gets the tool for Macs with an Apple chip and pairs it. `-f` stops at a page that is missing. `curl` is on every Mac, and a file it fetches is not held back by
 * Gatekeeper the way a browser download is. It unpacks into a folder that has to stay where it is.
 */
export const PAIR_ON_A_MAC = `mkdir -p ~/drawplate && cd ~/drawplate && curl -fL ${REPO_URL}/releases/latest/download/drawplate-macos-arm64.tar.gz | tar xz && ./drawplate pair-orca`;
/** Downloads the 64-bit Windows CLI archive with built-in `curl.exe` (`-f` stops on HTTP errors), unpacks into `$HOME\drawplate`, and pairs Snapmaker Orca. */
export const PAIR_ON_WINDOWS = `New-Item -ItemType Directory -Force "$HOME\\drawplate" | Out-Null; Set-Location "$HOME\\drawplate"; curl.exe -fLo drawplate.zip ${REPO_URL}/releases/latest/download/drawplate-windows-x86_64.zip; if ($LASTEXITCODE -eq 0) { Expand-Archive -Force drawplate.zip .; Remove-Item drawplate.zip; .\\drawplate.exe pair-orca }`;
/** Downloads the 64-bit Linux (`x86_64`) CLI archive into `~/drawplate` and pairs Snapmaker Orca. */
export const PAIR_ON_LINUX = `mkdir -p ~/drawplate && cd ~/drawplate && curl -fL ${REPO_URL}/releases/latest/download/drawplate-linux-x86_64.tar.gz | tar xz && ./drawplate pair-orca`;

export type PairSystem = 'mac' | 'windows' | 'linux';

export const PAIR_COMMANDS: readonly {
  id: PairSystem;
  label: string;
  shell: string;
  note: string;
  command: string;
}[] = [
  { id: 'mac', label: 'Mac', shell: 'Terminal', note: 'Apple chips only.', command: PAIR_ON_A_MAC },
  { id: 'windows', label: 'Windows', shell: 'PowerShell', note: '64-bit Windows 10 or 11.', command: PAIR_ON_WINDOWS },
  { id: 'linux', label: 'Linux', shell: 'Terminal', note: '64-bit x86_64 Linux.', command: PAIR_ON_LINUX },
];
/** Where the public copy lives. The build puts it on share cards, and the truth gate checks the guides against it. */
export const SITE_URL = 'https://drawplate.dirstein.dev';
/** The public copy has no home server behind it, so it never asks for a printer. */
export const onPublicSite = () =>
  location.hostname === new URL(SITE_URL).hostname || location.hostname.endsWith('.github.io');
export const POLYMERS = [
  'PLA',
  'PETG',
  'PETG-CF',
  'TPU',
  'PEBA',
  'ABS',
  'ASA',
  'PA',
  'PC',
  'PVA',
] as const;

/** The side of the U1's plate. */
export const BED_MM = 270;

export const HEAD_COLORS = ['#2A2D32', '#0D9488', '#E8DFCE', '#7A5CC8'] as const;

export type Tone = 'pass' | 'warn' | 'fail';

export function safeHex(raw: string | undefined, fallback = '#5B5A54'): string {
  return typeof raw === 'string' && /^#[0-9a-fA-F]{6}$/.test(raw.trim()) ? raw.trim() : fallback;
}
