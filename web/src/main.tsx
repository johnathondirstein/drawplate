import './early';
import './index.css';
import { createRoot } from 'react-dom/client';
import { flushSync } from 'react-dom';
import App, { loadPage } from './App';
import { installPageApi } from './lib/pageApi';
import './workspace.css';

/** How long a page may take to arrive before its outline is shown instead. */
const OUTLINE_MS = 100;

installPageApi();
const root = createRoot(document.getElementById('root')!);
// The page's own script comes in the same trip as this one, so waiting a moment for it saves an outline
// that would be thrown away at once. The first picture is then made in one go.
void Promise.race([
  loadPage(location.pathname),
  new Promise((done) => setTimeout(done, OUTLINE_MS)),
]).then(() => flushSync(() => root.render(<App />)));
