/** Which files work, and where each one comes from. Shown when a file could not be opened. */
export function FormatGuide() {
  return (
    <div className="formats">
      <section>
        <svg {...ART}>
          <path d="M24 4 40 12v18l-16 8L8 30V12Z" />
          <path d="m8 12 16 8 16-8M24 20v18" />
          <path d="M2 44h44" stroke="var(--line-strong)" />
        </svg>
        <div>
          <h2 className="label">Before slicing</h2>
          <p>
            A <code>.3mf</code> or <code>.stl</code> from MakerWorld, Printables or your own CAD.
          </p>
        </div>
      </section>
      <section>
        <svg {...ART}>
          <path d="M20 2h8v5l-4 5-4-5Z" />
          <path d="M16 19h16M12 25.5h24M10 32h28M10 38.5h28" />
          <path d="M2 44h44" stroke="var(--line-strong)" />
        </svg>
        <div>
          <h2 className="label">After slicing</h2>
          <p>
            A <code className="nowrap">.gcode.3mf</code> from Snapmaker Orca:{' '}
            <strong>File &gt; Export &gt; Export plate sliced file</strong>.
          </p>
        </div>
      </section>
    </div>
  );
}

const ART = {
  width: 48,
  height: 48,
  viewBox: '0 0 48 48',
  fill: 'none',
  stroke: 'var(--ink)',
  strokeWidth: 2,
  strokeLinecap: 'round',
  strokeLinejoin: 'round',
  'aria-hidden': true,
} as const;
