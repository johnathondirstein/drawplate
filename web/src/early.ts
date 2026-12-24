/**
 * The first script of every page. It runs as soon as it arrives, while React and the page's own code are
 * still on the way, so it stays small. An address that names an example needs the engine whatever
 * happens next. The page finds the work already going, see `takeEarlyWorker`.
 */
import { startEarlyWorker } from './lib/earlyWorker';
import { exampleSource, isModelExample } from './lib/sources';

// The same address as `app` in Navigation.tsx, which would bring React in with it.
if (location.pathname.replace(/\/$/, '') === import.meta.env.BASE_URL + 'app') {
  const example = exampleSource(new URLSearchParams(location.search).get('sample'));
  if (example) startEarlyWorker(isModelExample(example) ? undefined : example.sample);
}
