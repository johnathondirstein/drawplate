import { Fragment, useRef, type ReactNode } from 'react';
import { openedLine } from '../../lib/openedFiles';
import { MODEL_EXAMPLES, openedSources, PRINT_EXAMPLES, type Source } from '../../lib/sources';
import { Chevron, FileIcon, Popover } from '../Inspector';
import { SentinelBar } from '../link/SentinelBar';
import { app, DropZone, SiteHeader, type Navigation } from '../Navigation';

/**
 * The frame around every Studio screen: reuses the exact shared SiteHeader so switching between
 * Overview, Studio, Watch, and Proof & CLI never shifts the header or breaks visual continuity.
 */
export function StudioShell({
  nav,
  source,
  children,
}: {
  nav: Navigation;
  source?: Source;
  /** Gets the function that opens the file dialog. */
  children: (open: () => void) => ReactNode;
}) {
  const input = useRef<HTMLInputElement>(null);
  const open = () => input.current?.click();
  const load = (file: File) => nav.go(app, file);
  return (
    <div className="studio-sheet">
      <DropZone open={load} />
      <SiteHeader nav={nav} page="studio" />
      <SentinelBar compact />
      <main className="wrap studio-column">
        {source && (
          <div className="studio-toolbar">
            <FileSwitcher
              source={source}
              choose={(s) => nav.go(s.file ? app : app + '?sample=' + s.sample, s.file)}
            />
            {source.origin === 'user' && (
              <button
                type="button"
                className="btn btn-raised toolbar-open"
                aria-label="Open another file"
                onClick={open}
              >
                <span className="roomy">Open another file</span>
                <span className="tight">Open</span>
              </button>
            )}
          </div>
        )}
        <input
          type="file"
          hidden
          ref={input}
          accept=".3mf,.stl,.gcode,.gco,.g"
          aria-label="Choose a file"
          onChange={(e) => {
            const file = e.target.files?.[0];
            if (file) load(file);
            e.target.value = '';
          }}
        />
        {children(open)}
      </main>
    </div>
  );
}

/** A long name breaks after a dash, a dot or an underscore before it breaks inside a word. */
function FileName({ name }: { name: string }) {
  return name.split(/(?<=[-._])/).map((part, i) => (
    <Fragment key={i}>
      {i > 0 && <wbr />}
      {part}
    </Fragment>
  ));
}

/** One button that says what is open, and one list to change it. */
function FileSwitcher({ source, choose }: { source: Source; choose: (s: Source) => void }) {
  const mine = openedSources();
  const row = (s: Source, close: () => void) => (
    <li key={s.sample ?? `${s.name}#${s.version}`}>
      <button
        type="button"
        className="file-row"
        aria-current={
          (s.sample ? s.sample === source.sample : s === source) ? 'true' : undefined
        }
        onClick={() => {
          close();
          choose(s);
        }}
      >
        <FileIcon size={20} />
        <span>
          <strong>{s.name}</strong>
          {s.about && <span className="small muted">{s.about}</span>}
          {s.openedAt !== undefined && (
            <span className="small muted">
              {openedLine({ openedAt: s.openedAt, checked: s.checked })}
            </span>
          )}
        </span>
      </button>
    </li>
  );
  return (
    <Popover
      className="switcher"
      label={`Open now: ${source.name}. Change file`}
      buttonClass="btn switcher-button"
      button={
        <>
          <FileIcon size={20} />
          <span className="switcher-name"><FileName name={source.name} /></span>
          <Chevron />
        </>
      }
    >
      {(close) => (
        <div className="stack">
          {!!mine.length && (
            <section>
              <h2 className="small muted">Your files from this session</h2>
              <ul>{mine.map((s) => row(s, close))}</ul>
            </section>
          )}
          <section>
            <h2 className="small muted">Example models</h2>
            <ul>{MODEL_EXAMPLES.map((s) => row(s, close))}</ul>
          </section>
          <section>
            <h2 className="small muted">Example sliced prints</h2>
            <ul>{PRINT_EXAMPLES.map((s) => row(s, close))}</ul>
          </section>
          <a className="btn btn-raised" href={app} onClick={close}>
            Back to start
          </a>
        </div>
      )}
    </Popover>
  );
}
