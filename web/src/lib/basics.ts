// The few values every page needs. They sit apart from drawplate.ts, so the front page does not have
// to load the engine code to draw a link or a filament color.

export const REPO_URL = 'https://github.com/johnathondirstein/drawplate';
/** True since the project opened. Set to false, no page links to the source, so nobody meets a 404. */
export const REPO_PUBLIC = true;
/**
 * Gets the tool for Macs with an Apple chip and pairs it. `-f` stops at a page that is missing. `curl` is on every Mac, and a file it fetches is not held back by
 * Gatekeeper the way a browser download is. It unpacks into a folder that has to stay where it is.
 */
export const PAIR_ON_A_MAC = `mkdir -p ~/drawplate && cd ~/drawplate && curl -fLo drawplate.tgz ${REPO_URL}/releases/latest/download/drawplate-macos-arm64.tar.gz && tar -xzf drawplate.tgz && rm -f drawplate.tgz && ./drawplate pair-orca`;
/** Downloads the 64-bit Windows CLI archive with built-in `curl.exe` (`-f` stops on HTTP errors), unpacks into `$HOME\drawplate`, and pairs Snapmaker Orca. */
export const PAIR_ON_WINDOWS = `New-Item -ItemType Directory -Force "$HOME\\drawplate" | Out-Null; Set-Location -ErrorAction Stop "$HOME\\drawplate"; curl.exe -fLo drawplate.zip ${REPO_URL}/releases/latest/download/drawplate-windows-x86_64.zip; if ($LASTEXITCODE -eq 0) { $ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force drawplate.zip .; Remove-Item drawplate.zip; .\\drawplate.exe pair-orca }`;
/** Downloads the 64-bit Linux (`x86_64`) CLI archive into `~/drawplate` and pairs Snapmaker Orca. */
export const PAIR_ON_LINUX = `mkdir -p ~/drawplate && cd ~/drawplate && curl -fLo drawplate.tgz ${REPO_URL}/releases/latest/download/drawplate-linux-x86_64.tar.gz && tar -xzf drawplate.tgz && rm -f drawplate.tgz && ./drawplate pair-orca`;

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

export const COCKPIT_RELEASE = 'v0.3.0';
export const COCKPIT_MARKER = `web/dist/.cockpit-${COCKPIT_RELEASE}`;
export const COCKPIT_MARKER_WIN = `web\\dist\\.cockpit-${COCKPIT_RELEASE}`;
export const COCKPIT_TAR_URL = `${REPO_URL}/releases/download/${COCKPIT_RELEASE}/drawplate-cockpit.tar.gz`;
export const COCKPIT_ZIP_URL = `${REPO_URL}/releases/download/${COCKPIT_RELEASE}/drawplate-cockpit.zip`;

export function detectPairSystem(
  ua: string = typeof navigator === 'undefined' ? '' : navigator.userAgent,
): PairSystem {
  if (/\bWin(?:dows|32|64)\b/i.test(ua)) return 'windows';
  if (/\bLinux\b/i.test(ua) && !/\bAndroid\b/i.test(ua)) return 'linux';
  return 'mac';
}

/** A full canonical IPv4 address (no octal leading zeros or 0.0.0.0), or an RFC 1123 .local name. */
export function isPrinterAddress(value: string): boolean {
  if (/^(\d{1,3}\.){3}\d{1,3}$/.test(value)) {
    const parts = value.split('.');
    return parts.every((part) => /^(0|[1-9]\d{0,2})$/.test(part) && Number(part) <= 255) && value !== '0.0.0.0';
  }
  return /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)*\.local$/i.test(value);
}

/**
 * Builds the zero-compile local `/watch` command for macOS, Windows, or Linux.
 * Downloads `drawplate-cockpit` for `COCKPIT_RELEASE` into `~/drawplate` (`$HOME\drawplate`) via a
 * fail-closed archive file (avoiding `bsdtar` 0-byte stdin exit-0 pipes), skips downloading on repeat
 * runs once `COCKPIT_MARKER` (the final archive entry) exists, upgrades in place when a newer
 * release command bumps `COCKPIT_RELEASE`, and keeps `DRAWPLATE_PIN` out of shell history and the parent shell.
 */
export function watchCommand(system: PairSystem, printer: string, shared: boolean): string {
  const target = isPrinterAddress(printer) ? printer : "'<printer-address>'";
  if (system === 'windows') {
    const setup = `New-Item -ItemType Directory -Force "$HOME\\drawplate" | Out-Null; Set-Location -ErrorAction Stop "$HOME\\drawplate"; if (-not (Test-Path "${COCKPIT_MARKER_WIN}")) { curl.exe -fLo drawplate-cockpit.zip ${COCKPIT_ZIP_URL}; if ($LASTEXITCODE -eq 0) { $ProgressPreference = 'SilentlyContinue'; Expand-Archive -Force drawplate-cockpit.zip .; Remove-Item drawplate-cockpit.zip } }; if (Test-Path "${COCKPIT_MARKER_WIN}")`;
    return shared
      ? `${setup} { $s = Read-Host -AsSecureString 'PIN, 8 or more characters'; $env:DRAWPLATE_PIN = [Net.NetworkCredential]::new('', $s).Password; try { node cockpit/server.mjs --printer ${target} --host 0.0.0.0 } finally { Remove-Item Env:DRAWPLATE_PIN -ErrorAction SilentlyContinue } }`
      : `${setup} { node cockpit/server.mjs --printer ${target} }`;
  }
  const setup = `mkdir -p ~/drawplate && cd ~/drawplate && ([ -f ${COCKPIT_MARKER} ] || (curl -fLo .cockpit.tgz ${COCKPIT_TAR_URL} && tar -xzf .cockpit.tgz && rm -f .cockpit.tgz)) && [ -f ${COCKPIT_MARKER} ]`;
  return shared
    ? `${setup} && (printf 'PIN, 8 or more characters: '; read -rs DRAWPLATE_PIN; echo; DRAWPLATE_PIN="$DRAWPLATE_PIN" exec node cockpit/server.mjs --printer ${target} --host 0.0.0.0)`
    : `${setup} && node cockpit/server.mjs --printer ${target}`;
}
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
