/* The address at the bottom of a shared picture */

/** Names that only work inside one home or one computer. */
const PRIVATE_NAME = /(^|\.)(localhost|local|lan|home|internal|localdomain|test|home\.arpa|ts\.net)$/i;

function publicAddress(url: URL): string | null {
  const host = url.hostname.replace(/\.$/, '');
  if (!/^https?:$/.test(url.protocol) || !host.includes('.') || PRIVATE_NAME.test(host)) return null;
  // A number is a computer on somebody's network, not an address to print on a picture.
  if (/^[\d.]+$/.test(host) || host.startsWith('[')) return null;
  return (host + (url.port ? ':' + url.port : '') + url.pathname).replace(/\/+$/, '');
}

/**
 * Where a reader can find this page, or null when there is no public address to give. A set address
 * wins. Otherwise it is the address this page was loaded from, so it is known to work.
 */
export function siteLabel(
  configured: string | undefined,
  page: { origin: string; base: string } | undefined,
): string | null {
  for (const make of [
    () => (configured?.trim() ? new URL(configured.trim()) : null),
    () => (page ? new URL(page.base, page.origin) : null),
  ]) {
    try {
      const url = make();
      const address = url && publicAddress(url);
      if (address) return address;
    } catch {
      // Not an address, so the next one is tried.
    }
  }
  return null;
}

/** The address a reader can open, or null on a home network. Set VITE_PUBLIC_SITE_URL to choose it. */
export const siteAddress = () =>
  siteLabel(import.meta.env.VITE_PUBLIC_SITE_URL, {
    origin: location.origin,
    base: import.meta.env.BASE_URL,
  });
