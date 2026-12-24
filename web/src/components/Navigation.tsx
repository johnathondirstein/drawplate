import { U1Activity } from './U1Activity';
import { useEffect, useRef, useState, useSyncExternalStore, type ReactNode } from 'react';
import { REPO_PUBLIC, REPO_URL } from '../lib/basics';
import { ignoredNote, readDropNote, setDropNote, watchDropNote } from '../lib/dropNotice';
import { useU1Link } from '../lib/useU1Link';
import { DrawplateMark } from './DrawplateMark';
import { LinkBadge } from './link/LinkBadge';

export const base = import.meta.env.BASE_URL;
export const app = base + 'app';
export const developers = base + 'developers';
export const watch = base + 'watch';

/** The four top-level pages that share one consistent navigation bar. */
export type Page = 'home' | 'studio' | 'watch' | 'developers';

export type Route = {
  path: string;
  query: URLSearchParams;
  hash: string;
  file?: File;
  /** This address had an opened file, and a reload has cleared it from memory. */
  forgotten: boolean;
};

export type Navigation = {
  go: (path: string, file?: File) => void;
  slate: boolean;
  toggle: () => void;
};

/** A link into the source code. It is not there at all while the project is private. */
export function RepoLink({
  path = '',
  className = 'btn',
  children,
}: {
  path?: string;
  className?: string;
  children: ReactNode;
}) {
  return REPO_PUBLIC ? (
    <a className={className} href={REPO_URL + path} target="_blank" rel="noreferrer">
      {children}
    </a>
  ) : null;
}

export function Brand() {
  return (
    <a className="brand" href={base} aria-label="Drawplate home">
      <DrawplateMark className="mark" />
      <span>Drawplate</span>
    </a>
  );
}

export function ThemeSwitch({
  slate,
  toggle,
  labeled = false,
}: Navigation & { labeled?: boolean }) {
  const next = slate ? 'light' : 'dark';
  return (
    <button
      type="button"
      className={labeled ? 'btn' : 'btn btn-icon'}
      onClick={toggle}
      aria-label={`Switch to the ${next} theme`}
    >
      <svg
        width="20"
        height="20"
        viewBox="0 0 20 20"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
        strokeLinejoin="round"
        aria-hidden="true"
      >
        {slate ? (
          <>
            <circle cx="10" cy="10" r="3.25" fill="currentColor" />
            <path d="M10 4V2M10 18v-2M4 10H2M18 10h-2M5.76 5.76 4.34 4.34M15.66 15.66l-1.42-1.42M5.76 14.24l-1.42 1.42M15.66 4.34l-1.42 1.42" />
          </>
        ) : (
          <path d="M17 11.4A7.2 7.2 0 1 1 8.6 3a6.2 6.2 0 0 0 8.4 8.4Z" />
        )}
      </svg>
      {labeled && <span>{slate ? 'Light theme' : 'Dark theme'}</span>}
    </button>
  );
}

const NAV_ITEMS: { page: Page; href: string; label: string }[] = [
  { page: 'home', href: base, label: 'Overview' },
  { page: 'studio', href: app, label: 'Studio' },
  { page: 'watch', href: watch, label: 'Watch' },
  { page: 'developers', href: developers, label: 'Developers' },
];

/**
 * The small-screen menu. The native dialog handles focus and Escape.
 */
export function Menu({ nav, page }: { nav: Navigation; page?: Page }) {
  const dialog = useRef<HTMLDialogElement>(null);
  const close = () => dialog.current?.close();
  return (
    <>
      <button
        type="button"
        className="btn btn-icon menu-button"
        aria-haspopup="dialog"
        aria-label="Menu"
        onClick={() => dialog.current?.showModal()}
      >
        <svg
          width="20"
          height="20"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
          strokeLinecap="round"
          aria-hidden="true"
        >
          <path d="M3 6h14M3 14h14" />
        </svg>
      </button>
      <dialog
        ref={dialog}
        className="drawer"
        aria-label="Menu"
        onClick={(e) => {
          const target = e.target as Element;
          if (target === dialog.current || target.closest('a, [data-close]')) close();
        }}
      >
        <div className="drawer-body">
          <div className="drawer-head">
            <span className="brand">
              <DrawplateMark className="mark" />
              Drawplate
            </span>
            <button type="button" className="btn" data-close="">
              Close
            </button>
          </div>
          <nav aria-label="Pages">
            {NAV_ITEMS.map((item) => (
              <a
                key={item.page}
                className="btn"
                href={item.href}
                aria-current={item.page === page ? 'page' : undefined}
              >
                {item.label}
              </a>
            ))}
            <RepoLink>Source on GitHub</RepoLink>
          </nav>
          <hr />
          <ThemeSwitch {...nav} labeled />
        </div>
      </dialog>
    </>
  );
}

function DeviceStatus({ page, example }: { page: Page; example: boolean }) {
  const link = useU1Link();
  // A live badge never sits next to an example.
  if (example || link.badgeState === 'none') {
    // No printer is linked, so no nozzle size is claimed here. Studio shows the one in use.
    return (
      <span className="device-chip wide-only" title="Built for Snapmaker U1 0.6 mm and 0.4 mm toolheads">
        <svg
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.8"
          strokeLinecap="round"
          strokeLinejoin="round"
          aria-hidden="true"
        >
          <path d="M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1ZM3 7h18M6.5 17h11M10 7v4l2 2 2-2V7" />
        </svg>
        Snapmaker U1
      </span>
    );
  }
  return <LinkBadge hideWhenNone={page === 'home'} watchOpen={page === 'watch' && new URLSearchParams(location.search).get('view') !== 'peel'} />;
}

/** Shared across Overview, Studio, Watch, and Proof & CLI so nothing shifts between pages. */
export function SiteHeader({
  nav,
  page,
  example = false,
}: {
  nav: Navigation;
  page: Page;
  /** The page is showing the built-in example, so nothing live is claimed beside it. */
  example?: boolean;
}) {
  const [scrolled, set] = useState(false);
  useEffect(() => {
    const scroll = () => set(window.scrollY > 8);
    scroll();
    window.addEventListener('scroll', scroll, { passive: true });
    return () => window.removeEventListener('scroll', scroll);
  }, []);
  return (
    <header className="site-header" data-scrolled={scrolled}>
      <div className="wrap">
        <Brand />
        <nav className="site-nav wide-only" aria-label="Main">
          {NAV_ITEMS.map((item) => (
            <a
              key={item.page}
              className="site-nav-link"
              href={item.href}
              aria-current={item.page === page ? 'page' : undefined}
            >
              {item.label}
            </a>
          ))}
        </nav>
        <div className="site-header-tools">
          <DeviceStatus page={page} example={example} />
          <span className="wide-only">
            <ThemeSwitch {...nav} />
          </span>
          <Menu nav={nav} page={page} />
        </div>
      </div>
    </header>
  );
}

export function SiteFooter() {
  return (
    <footer className="site-footer">
      <div className="wrap">
        <nav aria-label="Footer">
          <RepoLink>Source on GitHub</RepoLink>
          <a className="btn" href={app}>
            Studio
          </a>
          <a className="btn" href={watch}>
            Watch
          </a>
          <a className="btn" href={developers}>
            Developers
          </a>
          <a className="btn" href={developers + '#limits'}>
            Known limits
          </a>
          {/* The texts ship with the site, so these open wherever the site does. */}
          <a className="btn" href={base + 'LICENSE-MIT'} target="_blank" rel="noreferrer">
            MIT License
          </a>
          <a className="btn" href={base + 'LICENSE-APACHE'} target="_blank" rel="noreferrer">
            Apache 2.0 License
          </a>
          <a className="btn" href={base + 'THIRD_PARTY_NOTICES.md'} target="_blank" rel="noreferrer">
            Third-party notices
          </a>
        </nav>
        <p className="small muted">
          Independent community project. Not affiliated with or endorsed by Snapmaker.
        </p>
      </div>
    </footer>
  );
}

/** The whole window is the drop zone, so a near miss never makes the browser leave the page. */
export function DropZone({
  open,
  title = 'Drop a .3mf, .stl, or .gcode.3mf file',
  note = 'One file at a time. It opens on this computer and goes nowhere else.',
  many = false,
}: {
  /** Gets the first file, and the whole list for a page that takes more than one. */
  open: (file: File, all: File[]) => void;
  title?: string;
  note?: string;
  /** The page takes the whole list, and says itself what it could not use. */
  many?: boolean;
}) {
  const [over, set] = useState(false);
  const ignored = useSyncExternalStore(watchDropNote, readDropNote, readDropNote);
  const latest = useRef(open);
  latest.current = open;
  const takesMany = useRef(many);
  takesMany.current = many;
  useEffect(() => {
    const files = (e: DragEvent) => !!e.dataTransfer?.types.includes('Files');
    function drag(e: DragEvent) {
      if (!files(e)) return;
      e.preventDefault();
      set(true);
    }
    function leave(e: DragEvent) {
      if (!e.relatedTarget) set(false);
    }
    function drop(e: DragEvent) {
      if (!files(e)) return;
      e.preventDefault();
      set(false);
      const all = [...(e.dataTransfer?.files ?? [])];
      if (!all.length) return;
      setDropNote(takesMany.current ? null : ignoredNote(all.map((f) => f.name)));
      latest.current(all[0], all);
    }
    window.addEventListener('dragenter', drag);
    window.addEventListener('dragover', drag);
    window.addEventListener('dragleave', leave);
    window.addEventListener('drop', drop);
    return () => {
      window.removeEventListener('dragenter', drag);
      window.removeEventListener('dragover', drag);
      window.removeEventListener('dragleave', leave);
      window.removeEventListener('drop', drop);
    };
  }, []);
  return (
    <>
      {ignored && (
        <div className="notice wrap" role="status">
          <p>{ignored}</p>
          <button type="button" className="btn btn-quiet" onClick={() => setDropNote(null)}>
            Dismiss
          </button>
        </div>
      )}
      {over && (
        <div className="drop-halo">
          <div>
            <h2>{title}</h2>
            <p>{note}</p>
          </div>
        </div>
      )}
    </>
  );
}

export function Skeleton() {
  return (
    <>
      <header className="site-header">
        <div className="wrap">
          <Brand />
        </div>
      </header>
      <main className="wrap stack skeleton" aria-busy="true" aria-label="Loading">
        <div className="skeleton-grid">
          <div className="stack">
            <div className="ghost ghost-title" />
            <div className="ghost ghost-line" />
            <div className="ghost ghost-short" />
            <div className="ghost ghost-button" />
          </div>
          <U1Activity label="Opening Drawplate" />
        </div>
        <div className="skeleton-rail">
          <div className="ghost skeleton-cell" />
          <div className="ghost skeleton-cell" />
          <div className="ghost skeleton-cell" />
          <div className="ghost skeleton-cell" />
        </div>
      </main>
    </>
  );
}
