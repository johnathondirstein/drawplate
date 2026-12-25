import { useEffect, useState, type ReactNode } from 'react';
import { DevFold } from './DevFold';

/**
 * Detail that a wide page shows at once and a phone keeps behind one row, so the whole page can be
 * scanned there. An address that names the section, or something inside it, opens it.
 */
export function PhoneFold({ label, section, children }: { label: string; section: string; children: ReactNode }) {
  const [phone, setPhone] = useState(() => window.matchMedia('(max-width: 767px)').matches);
  useEffect(() => {
    const query = window.matchMedia('(max-width: 767px)');
    const sync = () => setPhone(query.matches);
    sync();
    query.addEventListener('change', sync);
    return () => query.removeEventListener('change', sync);
  }, []);
  if (!phone) return children;
  return (
    <DevFold name={label} opensWith={section}>
      {children}
    </DevFold>
  );
}
