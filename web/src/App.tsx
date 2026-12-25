import {
  Component,
  type ReactNode,
  useLayoutEffect,
  useRef,
  useState,
  useEffect,
} from 'react';
import { flushSync } from 'react-dom';
import { app, base, developers, Skeleton, watch, type Route } from './components/Navigation';
import { later } from './lib/later';
import { recall, remember } from './lib/sources';
import { U1LinkProvider } from './lib/useU1Link';
import LandingPage from './pages/LandingPage';

/** Without its page there is nothing to show, so this goes to the error page and its reload button. */
const NoPage = (): ReactNode => {
  throw new Error('This page did not load');
};
const WorkbenchPage = later(() => import('./pages/WorkbenchPage').then((m) => m.default), NoPage);
const DevelopersPage = later(() => import('./pages/DevelopersPage').then((m) => m.default), NoPage);
const WatchPage = later(() => import('./pages/Tools').then((m) => m.default), NoPage);

/** Fetches the script of the page at this address. The overview is part of the first one. */
export async function loadPage(pathname: string) {
  const pages = { [app]: WorkbenchPage, [developers]: DevelopersPage, [watch]: WatchPage };
  await pages[pathname.replace(/\/$/, '')]?.load();
}

type Theme = 'ceramic' | 'slate';

/** Addresses from earlier versions, so old links and bookmarks still land in the right place. */
const moved: Record<string, string> = {
  developers,
  proofs: developers,
  watch,
  convert: app + '?sample=nozzle-caddy',
  check: app,
};

function current(): Route {
  const mode = new URLSearchParams(location.search).get('mode');
  if (mode && Object.hasOwn(moved, mode)) {
    // A dropped file or a named sample decides for itself what the studio shows.
    const keep = mode === 'check' || mode === 'convert' ? location.search : '';
    const query = new URLSearchParams(keep);
    query.delete('mode');
    const rest = query.toString();
    history.replaceState(history.state, '', rest ? app + '?' + rest : moved[mode]);
  }
  // The printer console used to be the last section of the developer page.
  if (location.pathname.replace(/\/$/, '') === developers && location.hash === '#live')
    history.replaceState(history.state, '', watch);
  const key = (history.state as { file?: unknown } | null)?.file;
  const file = recall(key);
  return {
    path: location.pathname.replace(/\/$/, ''),
    query: new URLSearchParams(location.search),
    hash: location.hash.slice(1),
    file,
    forgotten: key != null && !file,
  };
}

class ErrorBoundary extends Component<{ children: ReactNode }> {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    if (!this.state.failed) return this.props.children;
    return (
      <main className="message-page" role="alert">
        <h1>Something went wrong</h1>
        <p>Reload the page, then open your file again. Your original file is unchanged.</p>
        <button
          type="button"
          className="btn btn-primary btn-large"
          onClick={() => location.reload()}
        >
          Reload Drawplate
        </button>
      </main>
    );
  }
}

export default function App() {
  const [route, setRoute] = useState(current);
  const pathRef = useRef(route.path);
  pathRef.current = route.path;

  function applyRoute(next: Route, scrollAndFocus: boolean) {
    const prevPath = pathRef.current;
    const distinctPage = next.path !== prevPath;
    const doc = document as Document & {
      startViewTransition?: (cb: () => void) => { finished: Promise<void> };
    };
    const canTransition =
      distinctPage &&
      typeof doc.startViewTransition === 'function' &&
      window.matchMedia('(prefers-reduced-motion: no-preference)').matches;

    const focusMain = () => {
      if (!distinctPage || !scrollAndFocus) return;
      const active = document.activeElement;
      if (active && active !== document.body && document.contains(active)) return;
      const main = document.querySelector('main');
      if (main instanceof HTMLElement) {
        if (!main.hasAttribute('tabindex')) main.setAttribute('tabindex', '-1');
        main.focus({ preventScroll: true });
      }
    };

    if (canTransition) {
      const vt = doc.startViewTransition!(() => {
        flushSync(() => setRoute(next));
        if (scrollAndFocus) window.scrollTo(0, 0);
      });
      const settle = () => {
        if (pathRef.current === next.path) focusMain();
      };
      vt.finished.then(settle, settle);
    } else {
      setRoute(next);
      if (scrollAndFocus) {
        window.scrollTo(0, 0);
        requestAnimationFrame(focusMain);
      }
    }
  }
  const [theme, setTheme] = useState<Theme>(() => {
    try {
      const saved = localStorage.getItem('drawplate-theme');
      if (saved === 'slate' || saved === 'ceramic') return saved;
    } catch {}
    return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'slate' : 'ceramic';
  });
  useLayoutEffect(() => {
    document.documentElement.dataset.theme = theme;
  }, [theme]);
  useEffect(() => {
    function pop() {
      applyRoute(current(), false);
    }
    window.addEventListener('popstate', pop);
    return () => window.removeEventListener('popstate', pop);
  }, []);
  useEffect(() => {
    document.title =
      route.path === app
        ? 'Studio / Drawplate'
        : route.path === developers
          ? 'Developers / Drawplate'
          : route.path === watch
            ? 'Watch / Drawplate'
            : 'Drawplate for Snapmaker U1';
  }, [route.path]);
  const nav = {
    slate: theme === 'slate',
    toggle: () => {
      const next = theme === 'ceramic' ? 'slate' : 'ceramic';
      setTheme(next);
      try {
        localStorage.setItem('drawplate-theme', next);
      } catch {}
    },
    go: (path: string, file?: File) => {
      const state = file ? { file: remember(file) } : null;
      const here = location.pathname + location.search + location.hash;
      if (path !== here || state || history.state?.file != null) history.pushState(state, '', path);
      applyRoute(current(), !path.includes('#'));
    },
  };
  return (
    <ErrorBoundary>
      <U1LinkProvider>
      <div
        onClick={(e) => {
          if (e.button || e.defaultPrevented || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey)
            return;
          const link = (e.target as Element).closest('a');
          const norm = (p: string) => p.replace(/\/+$/, '') || '/';
          if (
            link &&
            !link.target &&
            !link.hasAttribute('download') &&
            link.origin === location.origin &&
            [base, app, developers, watch].map(norm).includes(norm(link.pathname))
          ) {
            e.preventDefault();
            nav.go(link.pathname + link.search + link.hash);
          }
        }}
      >
        {route.path === app ? (
          <WorkbenchPage waiting={<Skeleton />} nav={nav} route={route} />
        ) : route.path === developers ? (
          <DevelopersPage waiting={<Skeleton />} nav={nav} route={route} />
        ) : route.path === watch ? (
          <WatchPage waiting={<Skeleton />} nav={nav} route={route} />
        ) : (
          <LandingPage nav={nav} />
        )}
      </div>
      </U1LinkProvider>
    </ErrorBoundary>
  );
}
