import { useEffect, useState } from 'react';

export function Copy({
  value,
  label,
  className = 'btn btn-raised',
}: {
  value: string;
  label: string;
  className?: string;
}) {
  const [result, set] = useState('');
  useEffect(() => {
    if (!result) return;
    const timeout = setTimeout(() => set(''), 2000);
    return () => clearTimeout(timeout);
  }, [result]);
  return (
    <button
      type="button"
      className={className}
      onClick={async () => {
        try {
          await navigator.clipboard.writeText(value);
          set('Copied');
        } catch {
          set('Select the text to copy it');
        }
      }}
    >
      <span aria-live="polite">{result || label}</span>
    </button>
  );
}
