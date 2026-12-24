/** Brings something into view, without motion for anyone who asked for less of it. */
export function reveal(element: Element | null, block: ScrollLogicalPosition = 'nearest') {
  const still = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  element?.scrollIntoView({ block, behavior: still ? 'auto' : 'smooth' });
}

/**
 * Takes a person from the main button to the section that does the job. The focus goes along, to the
 * first field when there is one and to the heading otherwise.
 */
export function goTo(titleId: string) {
  const title = document.getElementById(titleId);
  const section = title?.closest('section, form');
  if (!title || !section) return;
  const field = section.querySelector<HTMLElement>('select');
  if (!field) title.tabIndex = -1;
  (field ?? title).focus({ preventScroll: true });
  reveal(section, 'start');
}
