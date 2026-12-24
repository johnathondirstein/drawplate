// The few values every page needs. They sit apart from drawplate.ts, so the front page does not have
// to load the engine code to draw a link or a filament color.

export const REPO_URL = 'https://github.com/johnathondirstein/drawplate';
/** True since the project opened. Set to false, no page links to the source, so nobody meets a 404. */
export const REPO_PUBLIC = true;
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

export const HEAD_COLORS = ['#2A2D32', '#0D9488', '#E8DFCE', '#7A5CC8'] as const;

export type Tone = 'pass' | 'warn' | 'fail';

export function safeHex(raw: string | undefined, fallback = '#5B5A54'): string {
  return typeof raw === 'string' && /^#[0-9a-fA-F]{6}$/.test(raw.trim()) ? raw.trim() : fallback;
}
