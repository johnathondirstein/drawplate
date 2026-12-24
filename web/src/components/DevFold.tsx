import { useState, type ReactNode } from 'react';

/**
 * A closed row on the Developers page. The text in it is in the page from the start, so a search
 * finds it. A part that needs the engine passes `lazy`, and then runs when somebody opens it.
 */
export function DevFold({
  name,
  id,
  opensWith,
  lazy = false,
  children,
}: {
  name: string;
  id?: string;
  /** Another address that opens this row too, such as "rules". */
  opensWith?: string;
  lazy?: boolean;
  children: ReactNode;
}) {
  const [seen, set] = useState(false);
  return (
    <details
      id={id}
      className="dev-fold"
      data-with={opensWith}
      onToggle={(e) => {
        if (e.currentTarget.open) set(true);
      }}
    >
      <summary>{name}</summary>
      <div className="dev-fold-body">{lazy && !seen ? null : children}</div>
    </details>
  );
}

/**
 * Opens whatever an address such as #prints or #rules names: the row itself, every row around it,
 * and the rows that open with that section. Answers the element to scroll to.
 */
export function openSection(name: string, doc: Document = document): HTMLElement | null {
  if (!/^[\w-]+$/.test(name)) return null;
  const target = doc.getElementById(name);
  if (!target) return null;
  for (let el: HTMLElement | null = target; el; el = el.parentElement)
    if (el.tagName === 'DETAILS') (el as HTMLDetailsElement).open = true;
  for (const row of doc.querySelectorAll<HTMLDetailsElement>(`details[data-with="${name}"]`)) row.open = true;
  return target;
}
