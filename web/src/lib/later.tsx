import { useEffect, useState, type ComponentType, type ReactNode } from 'react';

/** Shown in place of a part whose script never arrived, so the rest of the page stays usable. */
const Missing = () => (
  <p className="notice" role="alert">
    This part did not load. Check your connection, then reload the page and open your file again.
  </p>
);

/**
 * A part of the page whose script is fetched on its own, so the first answer does not wait for it.
 * Call `load` once it is likely to be needed. After that it draws at once, with nothing in between.
 * Until then `waiting` keeps its place.
 *
 * This is not `React.lazy`: once React has shown a Suspense fallback it holds the real part back until
 * 300 ms have passed, however soon the script arrives.
 */
export function later<P extends object>(
  get: () => Promise<ComponentType<P>>,
  missing: ComponentType = Missing,
) {
  let ready: ComponentType<P> | undefined, coming: Promise<ComponentType<P>> | undefined;
  const load = () =>
    (coming ??= get().then(
      (part) => (ready = part),
      (): ComponentType<P> => {
        coming = undefined;
        return missing as ComponentType<P>;
      },
    ));
  function Later({ waiting, ...props }: P & { waiting?: ReactNode }) {
    // Settled once for each place it is drawn in, so it never starts over halfway.
    const [Ready, arrive] = useState(() => ready as ComponentType<object> | undefined);
    useEffect(() => {
      if (Ready) return;
      let gone = false;
      void load().then((part) => {
        if (!gone) arrive(() => part as ComponentType<object>);
      });
      return () => {
        gone = true;
      };
    }, [Ready]);
    return Ready ? <Ready {...props} /> : <>{waiting}</>;
  }
  return Object.assign(Later, { load });
}
