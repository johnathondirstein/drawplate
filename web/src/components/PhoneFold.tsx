import { useState, type ReactNode } from 'react';
import { Disclosure } from './Inspector';

/**
 * Detail that a wide page shows at once and a phone keeps behind one button, so the whole page can be
 * scanned there. An address that names the section opens it.
 */
export function PhoneFold({ label, section, children }: { label: string; section: string; children: ReactNode }) {
  const [phone] = useState(() => window.matchMedia('(max-width: 767px)').matches);
  if (!phone) return children;
  return (
    <Disclosure label={label} start={window.location.hash === '#' + section}>
      {children}
    </Disclosure>
  );
}
