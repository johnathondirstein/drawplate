import type { SVGProps } from 'react';

/**
 * Stacked plate & release-layer geometric mark for Drawplate.
 */
export function DrawplateMark({
  className = 'mark',
  ...props
}: SVGProps<SVGSVGElement>) {
  return (
    <svg
      viewBox="0 0 36 34"
      fill="currentColor"
      aria-hidden="true"
      className={className}
      {...props}
    >
      <path d="M18 0 36 9 18 18 0 9Z" />
      <path d="M0 16.5l5-2.5 13 6.5L31 14l5 2.5-18 9Z" fill="var(--release, #0D9488)" />
      <path d="M0 24l5-2.5L18 28l13-6.5 5 2.5-18 9Z" />
    </svg>
  );
}
